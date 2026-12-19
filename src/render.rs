//! Plain-text rendering for the CLI. Terminal control characters in recorded text are neutralized.
use crate::provenance::{Claim, Comparison, FileReport, Side};
use crate::storage::EventRow;
use std::fmt::Write;

/// Replace control characters (incl. ESC) so recorded content cannot drive the terminal.
pub fn safe(s: &str) -> String {
    s.chars().map(|c| if c.is_control() && c != '\n' && c != '\t' { '\u{fffd}' } else { c }).collect()
}

/// Single-line fields (paths, ids, commands): ALL control characters, including newline and tab,
/// are replaced so recorded data can never forge additional output lines.
pub fn inline(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { '\u{fffd}' } else { c }).collect()
}

fn claim_line(out: &mut String, indent: &str, c: &Claim) {
    let _ = writeln!(out, "{indent}{} [{}; {}] {}", c.claim, c.status, c.rule, c.reasons.join(", "));
    for r in &c.evidence {
        let _ = writeln!(out, "{indent}    source: {} {} ({})", r.provider, r.kind, inline(&r.native_id));
    }
    if let Some(p) = &c.prompt {
        let first = p.lines().next().unwrap_or("");
        let _ = writeln!(out, "{indent}    prompt: {}", inline(first));
    }
}

fn side(s: Side) -> &'static str {
    match s {
        Side::Staged => "staged",
        Side::Unstaged => "unstaged",
        Side::Untracked => "untracked",
    }
}

pub fn changes(c: &Comparison) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "comparison {}", &c.id[..16]);
    if c.files.is_empty() {
        out.push_str("no changes\n");
    }
    for f in &c.files {
        file(&mut out, f);
    }
    for a in &c.attempts {
        let _ = writeln!(out, "attempt (no effect): {} on {} -> {}", a.reference.provider, inline(&a.path), a.outcome);
    }
    out
}

fn file(out: &mut String, f: &FileReport) {
    let _ = writeln!(out, "{} ({})", inline(&f.path), side(f.side));
    if let Some(u) = f.unsupported {
        let _ = writeln!(out, "  unsupported: {u}");
    }
    for (i, h) in f.hunks.iter().enumerate() {
        let _ = writeln!(out, "  hunk {} at old line {} (-{} +{})", i + 1, h.block.old_pos, h.block.removed.len(), h.block.added.len());
        if h.unknown {
            out.push_str("    unknown: no supported evidence links this change to a recorded action\n");
        }
        for c in &h.claims {
            claim_line(out, "    ", c);
        }
    }
    for c in &f.file_claims {
        claim_line(out, "  ", c);
    }
}

pub fn sessions(events: &[EventRow]) -> String {
    let mut out = String::new();
    let mut stream = "";
    for e in events {
        if e.stream_id != stream {
            stream = &e.stream_id;
            let _ = writeln!(out, "stream {}", &stream[..8]);
        }
        let line = match e.kind.as_str() {
            "message.user" => format!("prompt: {}", inline(e.payload["text"].as_str().unwrap_or("").lines().next().unwrap_or(""))),
            "file.edit.requested" => format!("edit requested: {}", e.payload["targets"].as_array().map_or("unknown targets".into(), |t| t.iter().filter_map(|x| x["rel_path"].as_str().or(x["path"].as_str())).collect::<Vec<_>>().join(", "))),
            "file.edit.completed" => "edit result reported".to_string(),
            "command.completed" => format!("command exit {}: {}", e.payload["exit_code"], inline(e.payload["command"].as_str().unwrap_or(""))),
            "tool.completed" if e.payload["outcome"] == "denied" || e.payload["outcome"] == "failed" => format!("tool {}", e.payload["outcome"].as_str().unwrap_or("")),
            _ => continue,
        };
        let _ = writeln!(out, "  #{:<4} {line}", e.ordinal);
    }
    if out.is_empty() {
        out.push_str("no recorded sessions\n");
    }
    out
}
