//! Native hook payloads (Claude Code shape validated against 2.1.353; Codex hooks share the
//! `hooks.json` structure but their payload shape has NOT been validated — see research notes).
use super::{bound, ev, NewEvent, MAX_ARTIFACT, MAX_COMMAND, MAX_PROMPT};
use serde_json::{json, Map, Value};

pub const MAX_RAW: usize = 1024 * 1024;
const EDIT_TOOLS: &[&str] = &["Edit", "Write", "MultiEdit", "NotebookEdit", "apply_patch"];

/// Reduce a raw hook payload to the minimal stored envelope. Everything else (model, context window,
/// transcript path, tool output bodies, environment) is discarded before persistence.
pub fn filter(raw: &Value) -> Option<Value> {
    let event = raw["hook_event_name"].as_str()?;
    if !matches!(event, "UserPromptSubmit" | "PreToolUse" | "PostToolUse" | "PostToolUseFailure") {
        return None;
    }
    let mut env = Map::new();
    env.insert("hook_event_name".into(), json!(event));
    for k in ["session_id", "cwd", "tool_name", "tool_use_id", "prompt_id"] {
        if let Some(v) = raw.get(k).filter(|v| v.is_string()) {
            env.insert(k.into(), v.clone());
        }
    }
    if let Some(p) = raw["prompt"].as_str() {
        env.insert("prompt".into(), json!(bound(p, MAX_PROMPT).0));
    }
    if let Some(inp) = raw["tool_input"].as_object() {
        let mut o = Map::new();
        for k in ["file_path", "notebook_path"] {
            if let Some(v) = inp.get(k).filter(|v| v.is_string()) {
                o.insert(k.into(), v.clone());
            }
        }
        for k in ["old_string", "new_string", "content", "patch", "input"] {
            if let Some(s) = inp.get(k).and_then(Value::as_str) {
                o.insert(k.into(), json!(bound(s, MAX_ARTIFACT).0));
            }
        }
        if let Some(s) = inp.get("command").and_then(Value::as_str) {
            o.insert("command".into(), json!(bound(s, MAX_COMMAND.max(MAX_ARTIFACT)).0));
        }
        env.insert("tool_input".into(), Value::Object(o));
    }
    if let Some(resp) = raw["tool_response"].as_object() {
        let mut o = Map::new();
        for k in ["filePath", "structuredPatch", "type", "userModified"] {
            if let Some(v) = resp.get(k) {
                o.insert(k.into(), v.clone());
            }
        }
        if let Some(s) = resp.get("content").and_then(Value::as_str) {
            o.insert("content".into(), json!(bound(s, MAX_ARTIFACT).0));
        }
        env.insert("tool_response".into(), Value::Object(o));
    }
    Some(Value::Object(env))
}

fn tool_family(name: &str) -> &'static str {
    match name {
        n if EDIT_TOOLS.contains(&n) => "file_edit",
        "Bash" => "shell",
        _ => "other",
    }
}

pub fn events(env: &Value, provider: &str) -> Vec<NewEvent> {
    let event = env["hook_event_name"].as_str().unwrap_or("");
    let session = &env["session_id"];
    let id = env["tool_use_id"].as_str().unwrap_or("");
    let name = env["tool_name"].as_str().unwrap_or("");
    let base = |extra: Value| {
        let mut v = json!({"source_mode": "hook", "provider": provider, "native_session_id": session, "prompt_id": env["prompt_id"]});
        if let (Some(a), Some(b)) = (v.as_object_mut(), extra.as_object()) {
            a.extend(b.clone());
        }
        v
    };
    let mut out = Vec::new();
    match event {
        "UserPromptSubmit" => out.push(ev("message.user", format!("hook:prompt:{}", env["prompt_id"].as_str().unwrap_or("")), None,
            base(json!({"text": env["prompt"], "truncated": false})))),
        "PreToolUse" => {
            out.push(ev("tool.requested", format!("hook:tool-use:{id}"), None, base(json!({"tool_use_id": id, "tool_name": name, "tool_family": tool_family(name)}))));
            let inp = &env["tool_input"];
            let patch_text = ["patch", "input", "command"].iter().find_map(|k| inp[*k].as_str().filter(|s| s.contains("*** Begin Patch")));
            if EDIT_TOOLS.contains(&name) || patch_text.is_some() {
                let targets = match patch_text {
                    Some(p) => Value::Array(super::codex::patch_targets(p)),
                    None => json!([{"path": inp["file_path"].as_str().or(inp["notebook_path"].as_str()), "operation": if name == "Write" {"write"} else {"modify"}}]),
                };
                out.push(ev("file.edit.requested", format!("hook:edit-request:{id}"), None, base(json!({"tool_use_id": id, "targets": targets}))));
            } else if name == "Bash" {
                out.push(ev("command.requested", format!("hook:command-request:{id}"), None, base(json!({"tool_use_id": id, "command": inp["command"]}))));
            }
        }
        "PostToolUse" | "PostToolUseFailure" => {
            let failed = event == "PostToolUseFailure";
            out.push(ev("tool.completed", format!("hook:tool-result:{id}"), None, base(json!({"tool_use_id": id, "outcome": if failed {"failed"} else {"succeeded"}}))));
            let resp = &env["tool_response"];
            if !failed && resp.get("structuredPatch").is_some() {
                out.push(ev("file.edit.completed", format!("hook:edit-result:{id}"), None, base(json!({
                    "tool_use_id": id, "reported": true, "file_path": resp["filePath"], "write_kind": resp["type"].as_str().unwrap_or("update"),
                    "structured_patch": resp["structuredPatch"], "user_modified": resp["userModified"], "content": resp["content"],
                }))));
            }
        }
        _ => {}
    }
    out
}
