//! Live capture: bounded hook ingestion into the SQLite inbox, atomic drain, and explicit hook
//! installation (issue #5 §3, #7). Capture never blocks or fails the agent.
use crate::adapters::hook;
use crate::ingest::{add_relative_paths, Provider};
use crate::storage::{EventInput, RecordInput, Store};
use crate::{Error, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Stored,
    Duplicate,
    /// deliberately not stored (unauthorized scope, unsupported event, oversize, malformed)
    Ignored(&'static str),
    /// should have been stored but the store was unavailable; reported to the caller, never to the agent
    Dropped(String),
}

/// Handle one hook invocation. The caller must emit a neutral provider response regardless of the result.
pub fn capture(root: &Path, provider: Provider, stdin: &[u8]) -> Outcome {
    if stdin.len() > hook::MAX_RAW {
        return Outcome::Ignored("oversize");
    }
    let Ok(raw) = serde_json::from_slice::<Value>(stdin) else { return Outcome::Ignored("malformed") };
    let Some(cwd) = raw["cwd"].as_str() else { return Outcome::Ignored("no_cwd") };
    let Some(env) = hook::filter(&raw) else { return Outcome::Ignored("unsupported_event") };
    let mut store = match Store::open_for_capture(root) {
        Ok(s) => s,
        Err(e) => return Outcome::Dropped(e.to_string()),
    };
    // Authorization is re-checked on every call: path alone is a hint, the registered worktree is identity.
    let (wt, generation) = match store.live_scope(Path::new(cwd)) {
        Ok(Some(x)) => x,
        Ok(None) => return Outcome::Ignored("unauthorized_scope"),
        Err(e) => return Outcome::Dropped(e.to_string()),
    };
    let mut env = env;
    let n = crate::redact::scrub_value(&mut env, None);
    if n > 0 {
        env["redactions"] = Value::from(n as u64);
    }
    let payload = env.to_string();
    let cid: String = Sha256::digest(format!("{}\0{}", provider.name(), payload).as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    match store.inbox_len() {
        Ok(n) if n >= MAX_INBOX => return Outcome::Ignored("inbox_full"),
        Err(e) => return Outcome::Dropped(e.to_string()),
        _ => {}
    }
    match store.inbox_insert(&cid, provider.name(), &wt, generation, &payload) {
        Ok(true) => Outcome::Stored,
        Ok(false) => Outcome::Duplicate,
        Err(e) => Outcome::Dropped(e.to_string()),
    }
}

/// Neutral hook response: never blocks, never alters the agent's decision.
/// Bound on undrained captures; further hooks are ignored (never blocking the agent) until drained.
pub const MAX_INBOX: i64 = 10_000;

pub const NEUTRAL_RESPONSE: &str = "{}";

/// Move pending inbox rows into the evidence store. Each row is ingested and deleted in one transaction.
pub fn drain(store: &mut Store, limit: usize) -> Result<usize> {
    let rows = store.inbox_pending(limit)?;
    let mut n = 0;
    for row in rows {
        let provider = if row.provider == "codex" { Provider::Codex } else { Provider::Claude };
        let env: Value = serde_json::from_str(&row.payload).map_err(|e| Error::Invalid(e.to_string()))?;
        let top = store.worktree_top(&row.worktree_id)?;
        let evs = hook::events(&env, provider.name());
        let payloads: Vec<String> = evs
            .iter()
            .map(|e| {
                let mut p = e.payload.clone();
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
        let stream = store.get_or_create_stream(provider.name(), Path::new(&format!("hook:{}", provider.name())), "g1")?;
        let events: Vec<EventInput> = evs
            .iter()
            .zip(&payloads)
            .map(|(e, p)| EventInput { extraction_key: Some(&e.extraction_key), revision: 1, kind: e.kind, occurred_at: None, payload: p })
            .collect();
        store.ingest_record(&RecordInput {
            stream_id: &stream,
            generation: "g1",
            ordinal: row.id as u64,
            locator_kind: "inbox",
            byte_offset: 0,
            next_offset: 0,
            anchor: "",
            worktree_id: Some(&row.worktree_id),
            ack_inbox: Some(row.id),
            events,
        })?;
        n += 1;
    }
    Ok(n)
}

// ------------------------------------------------------------------ hook installation

const EVENTS: &[&str] = &["UserPromptSubmit", "PreToolUse", "PostToolUse", "PostToolUseFailure"];
const MARKER: &str = "WAI_HOOK=1";

fn our_command(exe: &str, provider: &str) -> String {
    format!("{MARKER} '{}' capture --provider {provider}", exe.replace('\'', "'\\''"))
}
fn is_ours(cmd: &str) -> bool {
    cmd.starts_with(MARKER) && cmd.contains(" capture --provider ")
}

/// Add Wai's entries to a Claude `settings.json` / Codex `hooks.json` without touching anything else.
/// Returns the number of entries added. Refuses to modify a file that is not valid JSON.
pub fn install(path: &Path, exe: &str, provider: &str) -> Result<usize> {
    let mut doc: Value = if path.exists() { serde_json::from_slice(&std::fs::read(path)?).map_err(|e| Error::Invalid(format!("{}: {e}", path.display())))? } else { json!({}) };
    if !doc.is_object() {
        return Err(Error::Invalid("hook config root is not an object".into()));
    }
    let cmd = our_command(exe, provider);
    let hooks = doc.as_object_mut().unwrap().entry("hooks").or_insert_with(|| json!({}));
    let Some(hooks) = hooks.as_object_mut() else { return Err(Error::Invalid("\"hooks\" is not an object".into())) };
    let mut added = 0;
    for ev in EVENTS {
        let list = hooks.entry(*ev).or_insert_with(|| json!([]));
        let Some(list) = list.as_array_mut() else { return Err(Error::Invalid(format!("hooks.{ev} is not an array"))) };
        let present = list.iter().any(|g| g["hooks"].as_array().is_some_and(|h| h.iter().any(|x| x["command"].as_str().is_some_and(is_ours))));
        if !present {
            list.push(json!({"matcher": "", "hooks": [{"type": "command", "command": cmd}]}));
            added += 1;
        }
    }
    if added > 0 {
        write_atomic(path, &doc)?;
    }
    Ok(added)
}

/// Remove only entries owned by Wai; leave every other hook and key intact.
pub fn uninstall(path: &Path) -> Result<usize> {
    if !path.exists() {
        return Ok(0);
    }
    let mut doc: Value = serde_json::from_slice(&std::fs::read(path)?).map_err(|e| Error::Invalid(format!("{}: {e}", path.display())))?;
    let mut removed = 0;
    if let Some(hooks) = doc["hooks"].as_object_mut() {
        for list in hooks.values_mut().filter_map(Value::as_array_mut) {
            for g in list.iter_mut() {
                if let Some(h) = g["hooks"].as_array_mut() {
                    let before = h.len();
                    h.retain(|x| !x["command"].as_str().is_some_and(is_ours));
                    removed += before - h.len();
                }
            }
            list.retain(|g| g["hooks"].as_array().is_none_or(|h| !h.is_empty()));
        }
        hooks.retain(|_, v| v.as_array().is_none_or(|a| !a.is_empty()));
    }
    if removed > 0 {
        write_atomic(path, &doc)?;
    }
    Ok(removed)
}

fn write_atomic(path: &Path, doc: &Value) -> Result<()> {
    if path.exists() {
        let bak = path.with_extension("wai-backup");
        if !bak.exists() {
            std::fs::copy(path, bak)?;
        }
    }
    let tmp = path.with_extension("wai-tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(doc).map_err(|e| Error::Invalid(e.to_string()))?)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}
