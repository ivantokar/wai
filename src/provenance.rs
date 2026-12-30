//! Contextual diff and deterministic provenance (issue #4, contract §3).
//!
//! Claims are deliberately weak: a reported patch that exactly matches a current Git change is
//! `content_match` (observed equality) plus `current_attribution` (**inferred**, CP-03). Nothing in
//! this module returns an observed attribution: that needs historical state evidence we did not obtain.
use crate::storage::{EventRow, Store};
use crate::{git, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Unstaged,
    Staged,
    Untracked,
    /// Part of an existing commit (history view), not of the working tree.
    Committed,
}

/// One contiguous change: removed/added lines with the old-file position of the first affected line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Block {
    pub old_pos: u64,
    pub removed: Vec<String>,
    pub added: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reference {
    pub event_key: String,
    pub kind: String,
    pub provider: String,
    pub native_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Claim {
    pub claim: &'static str,
    pub status: &'static str,
    pub rule: &'static str,
    pub reasons: Vec<&'static str>,
    pub evidence: Vec<Reference>,
    pub prompt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HunkReport {
    pub block: Block,
    pub claims: Vec<Claim>,
    /// true when no claim was supported
    pub unknown: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Attempt {
    pub path: String,
    pub outcome: String,
    pub reference: Reference,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileReport {
    pub path: String,
    pub side: Side,
    pub hunks: Vec<HunkReport>,
    pub unsupported: Option<&'static str>,
    pub file_claims: Vec<Claim>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Comparison {
    /// pins the result to the exact repository state it was computed from
    pub id: String,
    pub files: Vec<FileReport>,
    /// edit attempts that did not take effect (denied/failed): shown, never used for attribution
    pub attempts: Vec<Attempt>,
}

// ---------------------------------------------------------------- Git side

pub fn parse_unified(text: &str) -> Vec<(String, Vec<Block>, Option<&'static str>)> {
    let mut files: Vec<(String, Vec<Block>, Option<&'static str>)> = Vec::new();
    let mut cur: Option<usize> = None;
    let mut open: Option<Block> = None;
    let mut in_hunk = false;
    let flush = |files: &mut Vec<(String, Vec<Block>, Option<&'static str>)>, cur: Option<usize>, open: &mut Option<Block>| {
        if let (Some(i), Some(b)) = (cur, open.take()) {
            files[i].1.push(b);
        }
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            flush(&mut files, cur, &mut open);
            in_hunk = false;
            let path = rest.split(" b/").last().unwrap_or(rest).to_string();
            let unsupported = if rest.contains('"') { Some("quoted_path") } else { None };
            files.push((path, Vec::new(), unsupported));
            cur = Some(files.len() - 1);
        } else if line.starts_with("Binary files ") || line.starts_with("GIT binary patch") {
            if let Some(i) = cur {
                files[i].2 = Some("binary");
            }
        } else if let Some(h) = line.strip_prefix("@@ -") {
            flush(&mut files, cur, &mut open);
            in_hunk = true;
            let old = h.split(' ').next().unwrap_or("");
            let (a, b) = old.split_once(',').map_or((old, "1"), |(a, b)| (a, b));
            let a: u64 = a.parse().unwrap_or(0);
            let b: u64 = b.parse().unwrap_or(1);
            let old_pos = if b == 0 { a + 1 } else { a };
            open = Some(Block { old_pos, removed: vec![], added: vec![] });
        } else if in_hunk {
            if let Some(b) = open.as_mut() {
                if let Some(r) = line.strip_prefix('-') {
                    b.removed.push(r.to_string());
                } else if let Some(r) = line.strip_prefix('+') {
                    b.added.push(r.to_string());
                }
            }
        }
    }
    flush(&mut files, cur, &mut open);
    files
}

/// Blocks (maximal -/+ runs) of a provider-reported unified patch (Codex) or structured hunk (Claude).
pub fn blocks_from_lines(old_start: u64, lines: &[String]) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut old_line = old_start;
    let mut run: Option<Block> = None;
    for l in lines {
        match l.chars().next() {
            Some('-') => {
                run.get_or_insert_with(|| Block { old_pos: old_line, removed: vec![], added: vec![] }).removed.push(l[1..].to_string());
                old_line += 1;
            }
            Some('+') => {
                run.get_or_insert_with(|| Block { old_pos: old_line, removed: vec![], added: vec![] }).added.push(l[1..].to_string());
            }
            Some('\\') => {}
            _ => {
                if let Some(b) = run.take() {
                    out.push(b);
                }
                old_line += 1;
            }
        }
    }
    if let Some(b) = run {
        out.push(b);
    }
    out
}

fn blocks_from_unified_text(text: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    let mut start = 1u64;
    let mut have = false;
    for l in text.lines() {
        if let Some(h) = l.strip_prefix("@@ -") {
            if have {
                out.extend(blocks_from_lines(start, &lines));
            }
            lines.clear();
            have = true;
            let old = h.split(' ').next().unwrap_or("");
            start = old.split(',').next().and_then(|a| a.parse().ok()).unwrap_or(1);
        } else if have {
            lines.push(l.to_string());
        }
    }
    if have {
        out.extend(blocks_from_lines(start, &lines));
    }
    out
}

// ---------------------------------------------------------------- Evidence side

#[derive(Debug, Clone)]
struct Reported {
    reference: Reference,
    path: String,
    /// Some(blocks) for reported patches; None for add/delete handled via `whole_file`
    blocks: Vec<Block>,
    whole_file_added: Option<Vec<String>>,
    session_stream: String,
    /// the provider's own session id (hook and transcript observations of one session share it)
    native_session: String,
    ordinal: u64,
    /// true when built from a successful edit *request* that has no reported effect (CP-07)
    intent: bool,
}

fn lines_of(s: &str) -> Vec<String> {
    s.lines().map(str::to_owned).collect()
}

fn provider_of(e: &EventRow) -> String {
    e.payload["provider"].as_str().unwrap_or("unknown").to_string()
}

fn native_id(e: &EventRow) -> String {
    for k in ["tool_use_id", "call_id", "native_item_id"] {
        if let Some(s) = e.payload[k].as_str() {
            return s.to_string();
        }
    }
    String::new()
}

fn collect_reported(events: &[EventRow]) -> Vec<Reported> {
    let mut out = Vec::new();
    for e in events.iter().filter(|e| e.kind == "file.edit.completed") {
        let reference = Reference { event_key: e.key.clone(), kind: e.kind.clone(), provider: provider_of(e), native_id: native_id(e) };
        let mk = |path: String, blocks: Vec<Block>, whole: Option<Vec<String>>| Reported {
            reference: reference.clone(), path, blocks, whole_file_added: whole, session_stream: e.stream_id.clone(), native_session: e.payload["native_session_id"].as_str().unwrap_or("").to_string(), ordinal: e.ordinal, intent: false,
        };
        if let Some(arr) = e.payload["changes"].as_array() {
            // Codex FileChange
            if e.payload["status"].as_str() != Some("completed") {
                continue;
            }
            for c in arr {
                let path = c["rel_path"].as_str().unwrap_or("").to_string();
                if path.is_empty() {
                    continue;
                }
                match c["operation"].as_str().unwrap_or("") {
                    "update" => out.push(mk(path, blocks_from_unified_text(c["unified_diff"].as_str().unwrap_or("")), None)),
                    "add" => out.push(mk(path, vec![], Some(lines_of(c["content"].as_str().unwrap_or(""))))),
                    "delete" => out.push(mk(path, vec![Block { old_pos: 1, removed: lines_of(c["content"].as_str().unwrap_or("")), added: vec![] }], None)),
                    _ => {}
                }
            }
        } else if let Some(path) = e.payload["rel_path"].as_str() {
            // Claude Edit/Write result
            let hunks = e.payload["structured_patch"].as_array().cloned().unwrap_or_default();
            let mut blocks = Vec::new();
            for h in &hunks {
                let lines: Vec<String> = h["lines"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default();
                blocks.extend(blocks_from_lines(h["oldStart"].as_u64().unwrap_or(1), &lines));
            }
            let whole = if e.payload["write_kind"] == "create" { e.payload["content"].as_str().map(lines_of) } else { None };
            out.push(mk(path.to_string(), blocks, whole));
        }
    }
    out.extend(collect_intents(events));
    out
}

/// CP-07: a successful `Edit` request whose effect was never reported (e.g. subagent transcripts carry
/// no structured result). The recorded intent, reduced to the lines that really change, is the only
/// content evidence. It can support an *inferred* attribution only; it never proves the file state.
fn collect_intents(events: &[EventRow]) -> Vec<Reported> {
    let ok: std::collections::BTreeSet<&str> = events
        .iter()
        .filter(|e| e.kind == "tool.completed" && e.payload["outcome"].as_str() == Some("succeeded"))
        .filter_map(|e| e.payload["tool_use_id"].as_str())
        .collect();
    let effect: std::collections::BTreeSet<&str> =
        events.iter().filter(|e| e.kind == "file.edit.completed").filter_map(|e| e.payload["tool_use_id"].as_str()).collect();
    let mut out = Vec::new();
    for e in events.iter().filter(|e| e.kind == "file.edit.requested") {
        let Some(id) = e.payload["tool_use_id"].as_str() else { continue };
        if !ok.contains(id) || effect.contains(id) || e.payload["intent"]["truncated"] == true {
            continue;
        }
        let (Some(old), Some(new)) = (e.payload["intent"]["old_string"].as_str(), e.payload["intent"]["new_string"].as_str()) else { continue };
        let Some(path) = e.payload["targets"][0]["rel_path"].as_str() else { continue };
        let (mut o, mut n) = (lines_of(old), lines_of(new));
        let pre = o.iter().zip(&n).take_while(|(a, b)| a == b).count();
        o.drain(..pre);
        n.drain(..pre);
        let suf = o.iter().rev().zip(n.iter().rev()).take_while(|(a, b)| a == b).count();
        o.truncate(o.len() - suf);
        n.truncate(n.len() - suf);
        if o.is_empty() && n.is_empty() {
            continue;
        }
        out.push(Reported {
            reference: Reference { event_key: e.key.clone(), kind: e.kind.clone(), provider: provider_of(e), native_id: id.to_string() },
            path: path.to_string(),
            blocks: vec![Block { old_pos: 0, removed: o, added: n }],
            whole_file_added: None,
            session_stream: e.stream_id.clone(),
            native_session: e.payload["native_session_id"].as_str().unwrap_or("").to_string(),
            ordinal: e.ordinal,
            intent: true,
        });
    }
    out
}

fn prompt_for(events: &[EventRow], r: &Reported) -> Option<String> {
    events
        .iter()
        .filter(|e| e.kind == "message.user" && e.stream_id == r.session_stream && e.ordinal <= r.ordinal)
        .max_by_key(|e| e.ordinal)
        .and_then(|e| {
            let t = e.payload["text"].as_str()?;
            // inside a subagent transcript the first "user" message is the parent agent's delegation
            Some(if e.payload["sidechain"] == true { format!("[delegated by parent agent] {t}") } else { t.to_owned() })
        })
}

/// Edit requests whose request never produced a reported effect, with their recorded outcome.
fn collect_attempts(events: &[EventRow]) -> Vec<Attempt> {
    let completed: BTreeMap<String, String> = events
        .iter()
        .filter(|e| e.kind == "tool.completed")
        .filter_map(|e| Some((e.payload["tool_use_id"].as_str()?.to_string(), e.payload["outcome"].as_str()?.to_string())))
        .collect();
    let effect: std::collections::BTreeSet<String> = events
        .iter()
        .filter(|e| e.kind == "file.edit.completed")
        .filter_map(|e| e.payload["tool_use_id"].as_str().map(str::to_owned))
        .collect();
    let mut out: Vec<Attempt> = Vec::new();
    for e in events.iter().filter(|e| e.kind == "file.edit.requested") {
        let Some(id) = e.payload["tool_use_id"].as_str() else { continue };
        if effect.contains(id) || out.iter().any(|a| a.reference.native_id == id) {
            continue;
        }
        let outcome = completed.get(id).cloned().unwrap_or_else(|| "unknown".into());
        for t in e.payload["targets"].as_array().into_iter().flatten() {
            if let Some(p) = t["rel_path"].as_str() {
                out.push(Attempt { path: p.to_string(), outcome: outcome.clone(), reference: Reference { event_key: e.key.clone(), kind: e.kind.clone(), provider: provider_of(e), native_id: id.to_string() } });
            }
        }
    }
    out
}

/// Shell commands that named `path` as a write target (CP-08). Failed or denied commands are excluded.
/// Relative targets are only tied to the worktree root when the command never changes directory.
fn shell_writes(events: &[EventRow], path: &str, top: &Path) -> (Vec<Reference>, Vec<&'static str>) {
    let bad: std::collections::BTreeSet<&str> = events
        .iter()
        .filter(|e| e.kind == "tool.completed" && e.payload["outcome"].as_str().is_some_and(|o| o != "succeeded"))
        .filter_map(|e| e.payload["tool_use_id"].as_str())
        .collect();
    let mut refs: Vec<Reference> = Vec::new();
    let mut kinds: Vec<&'static str> = Vec::new();
    for e in events.iter().filter(|e| e.kind == "command.requested" || e.kind == "command.completed") {
        if native_id(e).is_empty() && e.kind == "command.requested" {
            continue;
        }
        if bad.contains(native_id(e).as_str()) || e.payload["exit_code"].as_i64().is_some_and(|c| c != 0) {
            continue;
        }
        let Some(cmd) = e.payload["command"].as_str() else { continue };
        let t = crate::shellwrite::targets(cmd);
        for w in &t.writes {
            let rel = if let Some(abs) = w.target.strip_prefix('/') {
                Path::new(&format!("/{abs}")).strip_prefix(top).ok().map(|r| r.to_string_lossy().into_owned())
            } else if !w.resolved {
                None
            } else {
                Some(w.target.trim_start_matches("./").to_string())
            };
            let Some(rel) = rel.map(|r| r.trim_end_matches('/').to_string()).filter(|r| !r.is_empty() && !r.split('/').any(|c| c == "..")) else { continue };
            let dir_op = matches!(w.kind, "remove" | "restore" | "move_source");
            if rel == path || (dir_op && path.starts_with(&format!("{rel}/"))) {
                let r = Reference { event_key: e.key.clone(), kind: e.kind.clone(), provider: provider_of(e), native_id: native_id(e) };
                if !refs.iter().any(|x| x.event_key == r.event_key) {
                    refs.push(r);
                }
                if !kinds.contains(&w.kind) {
                    kinds.push(w.kind);
                }
            }
        }
    }
    (refs, kinds)
}

/// Shell commands that literally mention a path (weak, file-level candidates only).
fn shell_mentions(events: &[EventRow], path: &str) -> Vec<Reference> {
    events
        .iter()
        .filter(|e| e.kind == "command.completed" || e.kind == "command.requested")
        .filter(|e| e.payload["command"].as_str().is_some_and(|c| c.contains(path)))
        .map(|e| Reference { event_key: e.key.clone(), kind: e.kind.clone(), provider: provider_of(e), native_id: native_id(e) })
        .collect()
}

// ---------------------------------------------------------------- Classification

fn same_content(a: &Block, b: &Block) -> bool {
    a.removed == b.removed && a.added == b.added
}

fn classify_file(top: &Path, path: &str, side: Side, blocks: &[Block], reported: &[Reported], events: &[EventRow], unsupported: Option<&'static str>) -> FileReport {
    let mut report = FileReport { path: path.to_string(), side, hunks: vec![], unsupported, file_claims: vec![] };
    if unsupported.is_some() {
        return report;
    }
    let file_reported: Vec<&Reported> = reported.iter().filter(|r| r.path == path).collect();
    for b in blocks {
        let mut claims = Vec::new();
        // Candidate provider blocks with identical removed/added content.
        let content_hits: Vec<(&Reported, &Block)> = file_reported.iter().flat_map(|r| r.blocks.iter().map(move |pb| (*r, pb))).filter(|(_, pb)| same_content(pb, b)).collect();
        // Ambiguity: the same content appears in several current git blocks -> require positional equality.
        let git_dupes = blocks.iter().filter(|g| same_content(g, b)).count();
        let resolved: Vec<&(&Reported, &Block)> = if git_dupes > 1 {
            content_hits.iter().filter(|(_, pb)| pb.old_pos == b.old_pos).collect()
        } else {
            content_hits.iter().collect()
        };
        let (resolved_intent, resolved): (Vec<_>, Vec<_>) = resolved.into_iter().partition(|(r, _)| r.intent);
        if resolved.is_empty() && !resolved_intent.is_empty() {
            let actions: std::collections::BTreeSet<&str> = resolved_intent.iter().map(|(r, _)| r.reference.native_id.as_str()).collect();
            let mut reasons = vec!["exact_intent_lines", "request_reported_success", "no_reported_effect"];
            if actions.len() > 1 {
                reasons.push("multiple_compatible_contributions");
            }
            claims.push(Claim {
                claim: "current_attribution",
                status: "inferred",
                rule: "CP-07",
                reasons,
                evidence: resolved_intent.iter().map(|(r, _)| r.reference.clone()).collect(),
                prompt: prompt_for(events, resolved_intent[0].0),
            });
        } else if !resolved.is_empty() {
            let mut reasons = vec!["exact_removed_added_lines"];
            if resolved.iter().any(|(_, pb)| pb.old_pos != b.old_pos) {
                reasons.push("position_shifted");
            }
            if git_dupes > 1 {
                reasons.push("disambiguated_by_position");
            }
            let actions: std::collections::BTreeSet<(String, String)> =
                resolved.iter().map(|(r, _)| (r.reference.provider.clone(), r.reference.native_id.clone())).collect();
            if actions.len() > 1 {
                reasons.push("multiple_compatible_contributions");
            }
            if resolved.len() > actions.len() {
                // one call seen in several sessions is a fork or resume replaying its parent's history,
                // not independent corroboration
                let sessions: std::collections::BTreeSet<&str> = resolved.iter().map(|(r, _)| r.native_session.as_str()).filter(|n| !n.is_empty()).collect();
                reasons.push(if actions.len() == 1 && sessions.len() > 1 { "same_call_replayed_in_another_session" } else { "corroborated_by_multiple_observations" });
            }
            let evidence: Vec<Reference> = resolved.iter().map(|(r, _)| r.reference.clone()).collect();
            claims.push(Claim { claim: "content_match", status: "observed", rule: "exact-lines", reasons: reasons.clone(), evidence: evidence.clone(), prompt: None });
            claims.push(Claim {
                claim: "current_attribution",
                status: "inferred",
                rule: "CP-03",
                reasons: reasons.into_iter().chain(["provider_reported_patch_not_independent_state"]).collect(),
                evidence,
                prompt: prompt_for(events, resolved[0].0),
            });
        } else if git_dupes > 1 && !content_hits.is_empty() {
            claims.push(Claim { claim: "file_candidate", status: "inferred", rule: "CP-06", reasons: vec!["ambiguous_repeated_text"], evidence: content_hits.iter().map(|(r, _)| r.reference.clone()).collect(), prompt: None });
        }
        let unknown = claims.is_empty();
        report.hunks.push(HunkReport { block: b.clone(), claims, unknown });
    }
    // File-level context (CP-04): any recorded edit evidence or literal shell mention of this path.
    let mut evidence: Vec<Reference> = file_reported.iter().map(|r| r.reference.clone()).collect();
    let attributed: std::collections::BTreeSet<String> =
        report.hunks.iter().flat_map(|h| h.claims.iter().flat_map(|c| c.evidence.iter().map(|e| e.event_key.clone()))).collect();
    let mut reasons = Vec::new();
    if file_reported.iter().any(|r| !r.intent && !attributed.contains(&r.reference.event_key)) {
        reasons.push("reported_patch_not_in_current_diff");
    }
    if file_reported.iter().any(|r| r.intent && !attributed.contains(&r.reference.event_key)) {
        reasons.push("successful_edit_request_not_matched_in_current_diff");
    }
    // Shell commands that name this path as a write target (CP-08): stronger than a mention, still only a candidate.
    let any_unknown = report.hunks.iter().any(|h| h.unknown);
    let (writes, write_kinds) = if any_unknown { shell_writes(events, path, top) } else { (vec![], vec![]) };
    let written: std::collections::BTreeSet<String> = writes.iter().map(|r| r.event_key.clone()).collect();
    if !writes.is_empty() {
        let mut r = vec!["shell_command_writes_path"];
        r.extend(write_kinds);
        report.file_claims.push(Claim { claim: "file_candidate", status: "inferred", rule: "CP-08", reasons: r, evidence: writes, prompt: None });
    }
    // Shell mentions are weak and often read-only (cat, git diff): shown only for changes nothing else explains.
    let mut shell = if any_unknown { shell_mentions(events, path) } else { vec![] };
    shell.retain(|r| !written.contains(&r.event_key));
    if !shell.is_empty() {
        reasons.push("shell_command_mentions_path");
        evidence.extend(shell);
    }
    evidence.retain(|r| !attributed.contains(&r.event_key));
    if !evidence.is_empty() && !reasons.is_empty() {
        report.file_claims.push(Claim { claim: "file_candidate", status: "inferred", rule: "CP-04", reasons, evidence, prompt: None });
    }
    report
}

fn untracked_report(top: &Path, path: &str, reported: &[Reported], events: &[EventRow]) -> FileReport {
    let mut rep = FileReport { path: path.to_string(), side: Side::Untracked, hunks: vec![], unsupported: None, file_claims: vec![] };
    let Ok(bytes) = std::fs::read(top.join(path)) else { rep.unsupported = Some("unreadable"); return rep };
    let Ok(text) = String::from_utf8(bytes) else { rep.unsupported = Some("binary"); return rep };
    let cur = lines_of(&text);
    let hits: Vec<&Reported> = reported.iter().filter(|r| r.path == path && r.whole_file_added.as_ref() == Some(&cur)).collect();
    if !hits.is_empty() {
        let evidence: Vec<Reference> = hits.iter().map(|r| r.reference.clone()).collect();
        rep.file_claims.push(Claim { claim: "content_match", status: "observed", rule: "exact-file-content", reasons: vec!["whole_file_equals_reported_content"], evidence: evidence.clone(), prompt: None });
        rep.file_claims.push(Claim { claim: "current_attribution", status: "inferred", rule: "CP-03", reasons: vec!["whole_file_equals_reported_content", "provider_reported_patch_not_independent_state"], evidence, prompt: prompt_for(events, hits[0]) });
    } else {
        let (writes, write_kinds) = shell_writes(events, path, top);
        let written: std::collections::BTreeSet<String> = writes.iter().map(|r| r.event_key.clone()).collect();
        if !writes.is_empty() {
            let mut r = vec!["shell_command_writes_path"];
            r.extend(write_kinds);
            rep.file_claims.push(Claim { claim: "file_candidate", status: "inferred", rule: "CP-08", reasons: r, evidence: writes, prompt: None });
        }
        let mut evidence: Vec<Reference> = reported.iter().filter(|r| r.path == path).map(|r| r.reference.clone()).collect();
        evidence.extend(shell_mentions(events, path).into_iter().filter(|r| !written.contains(&r.event_key)));
        if !evidence.is_empty() {
            rep.file_claims.push(Claim { claim: "file_candidate", status: "inferred", rule: "CP-04", reasons: vec!["reported_content_differs_or_missing"], evidence, prompt: None });
        }
    }
    rep
}

/// Safety margin around a time window, for clock differences between a provider and Git.
pub const WINDOW_MARGIN_SECS: i64 = 86_400;

/// Earliest time at which evidence can matter for these paths: an uncommitted change cannot be explained
/// by an action that predates the commit its file was last changed in (that commit is the baseline the
/// diff is taken against). `at` is the revision whose history to look at (`None` = HEAD). Returns None
/// (no limit) when any path has no earlier commit, such as a new file, or there are too many paths.
fn baseline_since(top: &Path, paths: &[String], at: Option<&str>) -> Option<i64> {
    if paths.is_empty() || paths.len() > 64 {
        return None;
    }
    let mut oldest = i64::MAX;
    for p in paths {
        let spec = format!(":(literal){p}");
        let mut args = vec!["log", "-1", "--format=%ct"];
        if let Some(rev) = at {
            args.push(rev);
        }
        args.extend(["--", &spec]);
        let out = git::run(top, &args).ok()?;
        let t: i64 = String::from_utf8_lossy(&out).trim().parse().ok()?;
        oldest = oldest.min(t);
    }
    Some(oldest - WINDOW_MARGIN_SECS)
}

/// [`baseline_since`] at HEAD, for callers that hold a comparison.
pub fn baseline_since_paths(top: &Path, paths: &[String]) -> Option<i64> {
    let mut p = paths.to_vec();
    p.sort();
    p.dedup();
    baseline_since(top, &p, None)
}

/// Compute the contextual diff of a worktree and classify each change. Read-only.
///
/// Loads the compact event set (see [`Store::events_compact`]), limited to events after the baseline
/// of the changed files when every changed file has one, so memory follows recent activity, not the
/// whole retained history.
pub fn inspect(store: &Store, worktree_id: &str, top: &Path) -> Result<Comparison> {
    let mut h = Sha256::new();
    let head = git::run(top, &["rev-parse", "--verify", "-q", "HEAD"]).unwrap_or_default();
    h.update(top.as_os_str().as_encoded_bytes());
    h.update(&head);
    let mut diffs: Vec<(Side, String, Vec<Block>, Option<&'static str>)> = Vec::new();
    for (side, extra) in [(Side::Staged, Some("--cached")), (Side::Unstaged, None)] {
        let mut args = vec!["diff", "--no-ext-diff", "--no-textconv", "--no-color", "--no-renames", "-U0"];
        if let Some(x) = extra {
            args.push(x);
        }
        let out = git::run(top, &args)?;
        h.update([side as u8]);
        h.update(&out);
        for (path, blocks, unsupported) in parse_unified(&String::from_utf8_lossy(&out)) {
            diffs.push((side, path, blocks, unsupported));
        }
    }
    let untracked = git::run(top, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    h.update(&untracked);
    let untracked_paths: Vec<String> = untracked.split(|b| *b == 0).filter(|p| !p.is_empty()).map(|p| String::from_utf8_lossy(p).into_owned()).collect();
    let mut paths: Vec<String> = diffs.iter().map(|d| d.1.clone()).chain(untracked_paths.iter().cloned()).collect();
    paths.sort();
    paths.dedup();
    let tracked: Vec<String> = diffs.iter().map(|d| d.1.clone()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    let since = if untracked_paths.is_empty() { baseline_since(top, &tracked, None) } else { None };
    let events = store.events_compact(worktree_id, since, None)?;
    let reported = collect_reported(&events);
    let mut files = Vec::new();
    for (side, path, blocks, unsupported) in &diffs {
        files.push(classify_file(top, path, *side, blocks, &reported, &events, *unsupported));
    }
    for path in &untracked_paths {
        files.push(untracked_report(top, path, &reported, &events));
    }
    let id: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    // An attempt that already explains a hunk (CP-07) is not reported again as "no effect".
    let explained: std::collections::BTreeSet<&str> = files
        .iter()
        .flat_map(|f| f.hunks.iter().flat_map(|h| h.claims.iter()).chain(f.file_claims.iter()))
        .flat_map(|c| c.evidence.iter().map(|r| r.event_key.as_str()))
        .collect();
    let mut attempts = collect_attempts(&events);
    attempts.retain(|a| !explained.contains(a.reference.event_key.as_str()));
    Ok(Comparison { id, files, attempts })
}

/// Contextual diff of one existing commit (against its first parent; the root commit against nothing),
/// classified with the same exact-content rules as the working tree, then restricted by time. Read-only;
/// `rev` must be a hex object id.
///
/// Wai keeps no file-state snapshots, so it cannot prove which recorded action produced a committed
/// line. What it can do is rule things out: evidence reported *after* the commit was created cannot
/// explain it and is dropped. What remains is reported as a `historical_candidate` (never as the
/// working tree's `current_attribution`), qualified by whether the event time was known. Equal patch
/// text plus an earlier timestamp is compatibility, not proof of causality.
pub fn inspect_commit(store: &Store, worktree_id: &str, top: &Path, rev: &str) -> Result<Comparison> {
    if rev.len() < 7 || rev.len() > 64 || !rev.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(crate::Error::Invalid("not a commit id".into()));
    }
    let epochs = store.event_epochs(worktree_id)?;
    let committed_at: Option<i64> = String::from_utf8_lossy(&git::run(top, &["show", "-s", "--format=%ct", rev])?).trim().parse().ok();
    let out = git::run(top, &["show", "--no-ext-diff", "--no-textconv", "--no-color", "--no-renames", "-U0", "--format=", "-m", "--first-parent", rev])?;
    let mut h = Sha256::new();
    h.update(rev.as_bytes());
    h.update(&out);
    let diffs = parse_unified(&String::from_utf8_lossy(&out));
    let mut paths: Vec<String> = diffs.iter().map(|d| d.0.clone()).collect();
    paths.sort();
    paths.dedup();
    let since = baseline_since(top, &paths, Some(&format!("{rev}^")));
    let events = store.events_compact(worktree_id, since, committed_at)?;
    let reported = collect_reported(&events);
    let mut files: Vec<FileReport> = diffs
        .into_iter()
        .map(|(path, blocks, unsupported)| classify_file(top, &path, Side::Committed, &blocks, &reported, &events, unsupported))
        .collect();
    for f in &mut files {
        for hunk in &mut f.hunks {
            hunk.claims = std::mem::take(&mut hunk.claims).into_iter().filter_map(|c| restrict_to_commit_time(c, &epochs, committed_at)).collect();
            hunk.unknown = hunk.claims.is_empty();
        }
        f.file_claims = std::mem::take(&mut f.file_claims).into_iter().filter_map(|c| restrict_to_commit_time(c, &epochs, committed_at)).collect();
    }
    let id: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok(Comparison { id, files, attempts: Vec::new() })
}

/// Keep only evidence that could precede the commit. Returns None when nothing compatible is left.
fn restrict_to_commit_time(mut c: Claim, epochs: &std::collections::HashMap<String, Option<i64>>, committed_at: Option<i64>) -> Option<Claim> {
    let mut unknown_time = false;
    c.evidence.retain(|r| match (epochs.get(&r.event_key).copied().flatten(), committed_at) {
        (Some(t), Some(ct)) => t <= ct,
        _ => {
            unknown_time = true;
            true
        }
    });
    if c.evidence.is_empty() {
        return None;
    }
    c.reasons.push(if unknown_time { "evidence_time_unknown" } else { "evidence_not_later_than_commit" });
    if c.claim == "current_attribution" {
        c.claim = "historical_candidate";
        c.reasons.push("commit_time_alone_is_not_causal_proof");
    }
    Some(c)
}
