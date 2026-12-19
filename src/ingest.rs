//! Streaming, scoped, incremental historical import (contract §2).
use crate::adapters::{claude, codex, Parsed};
use crate::storage::{EventInput, RecordInput, Store};
use crate::Result;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub const MAX_LINE: usize = 8 * 1024 * 1024;
const ANCHOR_WINDOW: u64 = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Codex,
    Claude,
}
impl Provider {
    pub fn name(self) -> &'static str {
        match self {
            Provider::Codex => "codex",
            Provider::Claude => "claude-code",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub ordinal: u64,
    pub kind: &'static str,
    pub detail: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub records_seen: u64,
    pub records_new: u64,
    pub events_new: usize,
    pub skipped: u64,
    pub generation_reset: bool,
    /// import stopped before this ordinal because its cwd is not an authorized worktree
    pub stalled_unauthorized_at: Option<u64>,
    pub diagnostics: Vec<Diagnostic>,
}

fn anchor_window(f: &mut File, offset: u64) -> Result<String> {
    let start = offset.saturating_sub(ANCHOR_WINDOW);
    f.seek(SeekFrom::Start(start))?;
    let mut buf = vec![0u8; (offset - start) as usize];
    f.read_exact(&mut buf)?;
    Ok(Sha256::digest(&buf).iter().map(|b| format!("{b:02x}")).collect())
}

/// Add `rel_path` (worktree-relative) next to absolute paths found in targets/changes/file_path.
/// Paths outside the worktree keep only the native absolute path (opaque context, never rewritten).
pub fn add_relative_paths(payload: &mut Value, top: &Path) {
    let rel = |p: &str| Path::new(p).strip_prefix(top).ok().map(|r| r.to_string_lossy().into_owned());
    for key in ["targets", "changes"] {
        if let Some(arr) = payload[key].as_array_mut() {
            for t in arr {
                if let Some(r) = t["path"].as_str().and_then(rel) {
                    t["rel_path"] = Value::String(r);
                }
            }
        }
    }
    if let Some(r) = payload["file_path"].as_str().and_then(rel) {
        payload["rel_path"] = Value::String(r);
    }
}

fn worktree_for(cwd: &str, wts: &[(String, PathBuf)]) -> Option<String> {
    let c = Path::new(cwd);
    let c = std::fs::canonicalize(c).unwrap_or_else(|_| c.to_path_buf());
    wts.iter()
        .filter(|(_, top)| c.starts_with(top))
        .max_by_key(|(_, top)| top.components().count())
        .map(|(id, _)| id.clone())
}

/// Import (or incrementally resume) one provider file. Only complete lines are committed.
pub fn import_file(store: &mut Store, provider: Provider, path: &Path) -> Result<Report> {
    let mut rep = Report::default();
    let wts = store.authorized_worktrees()?;
    let mut f = File::open(path)?;
    let size = f.metadata()?.len();

    // Resolve stream generation; truncation or anchor mismatch starts a new generation.
    let latest = store.latest_stream(provider.name(), path)?;
    let (mut gen_n, mut start_ordinal, mut start_offset) = (1u64, 0u64, 0u64);
    if let Some((sid, n)) = &latest {
        gen_n = *n;
        if let Some((ord, off, anchor)) = store.checkpoint(sid)? {
            if off <= size && anchor_window(&mut f, off)? == anchor {
                start_ordinal = ord;
                start_offset = off;
            } else {
                gen_n += 1;
                rep.generation_reset = true;
            }
        }
    }
    let generation = format!("g{gen_n}");
    let stream_id = store.get_or_create_stream(provider.name(), path, &generation)?;

    f.seek(SeekFrom::Start(start_offset))?;
    let mut reader = BufReader::new(f);
    let mut ordinal = start_ordinal;
    let mut offset = start_offset;
    let mut cx = codex::State::default();
    let mut cl = claude::State::default();
    if start_offset > 0 {
        // Carried state (cwd/turn) is rebuilt from the stream's earlier records without re-storing them.
        replay_state(provider, path, start_offset, &mut cx, &mut cl)?;
    }
    let mut anchor_file = File::open(path)?;
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = reader.read_until(b'\n', &mut line)?;
        if n == 0 || line.last() != Some(&b'\n') {
            break; // EOF or a partially written last line: not committed yet
        }
        ordinal += 1;
        let this_off = offset;
        offset += n as u64;
        rep.records_seen += 1;
        let parsed: Parsed = if line.len() > MAX_LINE {
            rep.diagnostics.push(Diagnostic { ordinal, kind: "oversized_record", detail: format!("{} bytes", line.len()) });
            Parsed::default()
        } else {
            match serde_json::from_slice::<Value>(&line) {
                Ok(v) => match provider {
                    Provider::Codex => codex::parse_line(&v, &mut cx),
                    Provider::Claude => claude::parse_line(&v, &mut cl),
                },
                Err(e) => {
                    rep.diagnostics.push(Diagnostic { ordinal, kind: "malformed_json", detail: e.to_string() });
                    Parsed::default()
                }
            }
        };
        let wt = match &parsed.cwd {
            Some(c) => worktree_for(c, &wts),
            None => None,
        };
        if !parsed.events.is_empty() && wt.is_none() {
            // Metadata-only: content for an unauthorized/unresolved scope is never stored (contract §2).
            rep.stalled_unauthorized_at = Some(ordinal);
            rep.diagnostics.push(Diagnostic { ordinal, kind: "unauthorized_scope", detail: parsed.cwd.unwrap_or_default() });
            return Ok(rep);
        }
        if parsed.skipped.is_some() {
            rep.skipped += 1;
        }
        let top = wt.as_ref().and_then(|id| wts.iter().find(|(w, _)| w == id)).map(|(_, t)| t.clone());
        let payloads: Vec<String> = parsed
            .events
            .iter()
            .map(|e| {
                let mut p = e.payload.clone();
                p["provider"] = Value::String(provider.name().to_string());
                let n = crate::redact::scrub_value(&mut p, None);
                if n > 0 {
                    p["redactions"] = Value::from(n as u64);
                }
                if let Some(t) = &top {
                    add_relative_paths(&mut p, t);
                }
                p.to_string()
            })
            .collect();
        let anchor = {
            // checkpoint anchor covers the bytes up to and including this record
            anchor_window(&mut anchor_file, offset)?
        };
        let events: Vec<EventInput> = parsed
            .events
            .iter()
            .zip(&payloads)
            .map(|(e, p)| EventInput { extraction_key: Some(&e.extraction_key), revision: 1, kind: e.kind, occurred_at: e.occurred_at.as_deref(), payload: p })
            .collect();
        let out = store.ingest_record(&RecordInput {
            stream_id: &stream_id,
            generation: &generation,
            ordinal,
            locator_kind: "line",
            byte_offset: this_off,
            next_offset: offset,
            anchor: &anchor,
            worktree_id: wt.as_deref(),
            ack_inbox: None,
            events,
        })?;
        rep.records_new += out.record_new as u64;
        rep.events_new += out.events_new;
    }
    Ok(rep)
}

fn replay_state(provider: Provider, path: &Path, upto: u64, cx: &mut codex::State, cl: &mut claude::State) -> Result<()> {
    let mut r = BufReader::new(File::open(path)?.take(upto));
    let mut line = Vec::new();
    while r.read_until(b'\n', &mut line)? > 0 {
        if let Ok(v) = serde_json::from_slice::<Value>(&line) {
            match provider {
                Provider::Codex => drop(codex::parse_line(&v, cx)),
                Provider::Claude => drop(claude::parse_line(&v, cl)),
            }
        }
        line.clear();
    }
    Ok(())
}

/// Default native history locations (contract: respect CODEX_HOME / CLAUDE_CONFIG_DIR).
pub fn discover(provider: Provider) -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let mut out = Vec::new();
    match provider {
        Provider::Codex => {
            let root = std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".codex")).join("sessions");
            walk(&root, &mut out, &|p| {
                p.extension().is_some_and(|e| e == "jsonl") && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("rollout-"))
            });
        }
        Provider::Claude => {
            let root = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| home.join(".claude")).join("projects");
            walk(&root, &mut out, &|p| p.extension().is_some_and(|e| e == "jsonl"));
        }
    }
    out.sort();
    out
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>, want: &dyn Fn(&Path) -> bool) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => walk(&p, out, want),
            Ok(t) if t.is_file() && want(&p) => out.push(p),
            _ => {} // symlinks are not followed
        }
    }
}
