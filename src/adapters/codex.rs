//! Codex rollout adapter (validated against Codex 0.178.0 fixtures, research/m0.1).
use super::{bound, ev, Parsed, MAX_ARTIFACT, MAX_COMMAND, MAX_PROMPT};
use serde_json::{json, Value};

#[derive(Default)]
pub struct State {
    pub cwd: Option<String>,
    pub turn_id: Option<String>,
    pub sidechain: bool,
    /// native session id from session_meta; stamped on every event so sessions can be filtered and linked
    pub session_id: Option<String>,
}

/// Parse `*** Add|Update|Delete File: path` (and `*** Move to:`) headers of the apply_patch DSL.
pub fn patch_targets(patch: &str) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for line in patch.lines() {
        let (op, rest) = if let Some(r) = line.strip_prefix("*** Add File: ") {
            ("add", r)
        } else if let Some(r) = line.strip_prefix("*** Update File: ") {
            ("modify", r)
        } else if let Some(r) = line.strip_prefix("*** Delete File: ") {
            ("delete", r)
        } else if let Some(r) = line.strip_prefix("*** Move to: ") {
            if let Some(last) = out.last_mut() {
                last["operation"] = json!("rename");
                last["new_path"] = json!(r.trim());
            }
            continue;
        } else {
            continue;
        };
        out.push(json!({"path": rest.trim(), "operation": op}));
    }
    out
}

/// How an `apply_patch` invocation inside the JS wrapper can be understood.
#[derive(Debug, PartialEq)]
enum PatchInput {
    /// argument is a plain string literal: the patch DSL text
    Literal(String),
    /// apply_patch is called with a computed argument (observed in real runs): targets are unknown
    Dynamic,
    NotAPatch,
}

fn decode_patch(input: &str) -> PatchInput {
    const NEEDLE: &str = "tools.apply_patch(";
    let Some(i) = input.find(NEEDLE) else { return PatchInput::NotAPatch };
    let rest = input[i + NEEDLE.len()..].trim_start();
    if rest.starts_with('"') {
        let mut de = serde_json::Deserializer::from_str(rest).into_iter::<String>();
        if let Some(Ok(s)) = de.next() {
            return PatchInput::Literal(s);
        }
    }
    PatchInput::Dynamic
}

pub fn parse_line(v: &Value, st: &mut State) -> Parsed {
    let mut out = Parsed::default();
    let t = v["type"].as_str().unwrap_or("");
    let p = &v["payload"];
    let at = v["timestamp"].as_str().map(str::to_owned);
    match t {
        "session_meta" => {
            st.cwd = p["cwd"].as_str().map(str::to_owned);
            st.session_id = p["id"].as_str().map(str::to_owned);
            st.sidechain = p["thread_source"].as_str() == Some("guardian_review");
            out.events.push(ev(
                "session.started",
                "session_meta",
                p["timestamp"].as_str().map(str::to_owned),
                json!({"native_session_id": p["id"], "cwd": p["cwd"], "cli_version": p["cli_version"],
                       "source": p["source"], "sidechain": st.sidechain,
                       "parent_thread_id": p["parent_thread_id"], "git": p["git"], "history_mode": p["history_mode"]}),
            ));
        }
        "turn_context" => {
            if let Some(c) = p["cwd"].as_str() {
                st.cwd = Some(c.to_owned());
            }
            if let Some(id) = p["turn_id"].as_str() {
                st.turn_id = Some(id.to_owned());
            }
            out.skipped = Some("turn_context".into());
        }
        "event_msg" => match p["type"].as_str().unwrap_or("") {
            "task_started" => {
                st.turn_id = p["turn_id"].as_str().map(str::to_owned);
                out.skipped = Some("event_msg/task_started".into());
            }
            "item_completed" if !st.sidechain => item_completed(p, st, at, &mut out),
            other => out.skipped = Some(format!("event_msg/{other}")),
        },
        "response_item" if !st.sidechain => match p["type"].as_str().unwrap_or("") {
            "custom_tool_call" => tool_call(p, st, at, &mut out),
            "custom_tool_call_output" => {
                let id = p["call_id"].as_str().unwrap_or("");
                out.events.push(ev(
                    "tool.completed",
                    format!("tool-result:{id}"),
                    at,
                    // Codex records no success/failure here; the effect is a separate FileChange/CommandExecution item.
                    json!({"call_id": id, "turn_id": st.turn_id, "outcome": "unknown"}),
                ));
            }
            other => out.skipped = Some(format!("response_item/{other}")),
        },
        other => out.skipped = Some(other.to_owned()),
    }
    out.cwd = st.cwd.clone();
    if let Some(sid) = &st.session_id {
        for e in &mut out.events {
            if e.payload["native_session_id"].is_null() {
                e.payload["native_session_id"] = json!(sid);
            }
        }
    }
    out
}

fn tool_call(p: &Value, st: &State, at: Option<String>, out: &mut Parsed) {
    let id = p["call_id"].as_str().unwrap_or("").to_string();
    let name = p["name"].as_str().unwrap_or("");
    let input = p["input"].as_str().unwrap_or("");
    let decoded = decode_patch(input);
    let is_patch = decoded != PatchInput::NotAPatch;
    let family = if is_patch { "file_edit" } else if input.contains("exec_command") { "shell" } else { "other" };
    out.events.push(ev(
        "tool.requested",
        format!("tool-use:{id}"),
        at.clone(),
        json!({"call_id": id, "turn_id": st.turn_id, "tool_name": name, "tool_family": family}),
    ));
    match decoded {
        PatchInput::Literal(patch) => {
            let (text, truncated) = bound(&patch, MAX_ARTIFACT);
            out.events.push(ev(
                "file.edit.requested",
                format!("edit-request:{id}"),
                at,
                json!({"call_id": id, "turn_id": st.turn_id, "targets": patch_targets(&patch),
                       "intent": {"representation": if truncated {"truncated"} else {"full"}, "text": text}}),
            ));
        }
        PatchInput::Dynamic => out.events.push(ev(
            "file.edit.requested",
            format!("edit-request:{id}"),
            at,
            // computed argument: neither targets nor bytes are knowable from the record
            json!({"call_id": id, "turn_id": st.turn_id, "targets": Value::Null, "intent": Value::Null, "reason": "dynamic_patch_argument"}),
        )),
        PatchInput::NotAPatch => {}
    }
}

fn item_completed(p: &Value, st: &State, at: Option<String>, out: &mut Parsed) {
    let item = &p["item"];
    let id = item["id"].as_str().unwrap_or("");
    let turn = p["turn_id"].as_str().map(str::to_owned).or_else(|| st.turn_id.clone());
    match item["type"].as_str().unwrap_or("") {
        "UserMessage" => {
            let text: String = item["content"]
                .as_array()
                .map(|a| a.iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n"))
                .unwrap_or_default();
            let (text, truncated) = bound(&text, MAX_PROMPT);
            out.events.push(ev("message.user", format!("message:user:{id}"), at,
                json!({"native_message_id": id, "turn_id": turn, "text": text, "truncated": truncated})));
        }
        "AgentMessage" => {
            // a recorded statement of the agent, not a verified rationale; reasoning items are never stored
            let text: String = item["content"].as_array().map(|a| a.iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n")).unwrap_or_default();
            if !text.trim().is_empty() {
                let (text, truncated) = bound(&text, 16 * 1024);
                out.events.push(ev("message.agent", format!("message:agent:{id}"), at,
                    json!({"native_message_id": id, "turn_id": turn, "text": text, "truncated": truncated})));
            }
        }
        "FileChange" => {
            let mut changes: Vec<Value> = Vec::new();
            if let Some(map) = item["changes"].as_object() {
                for (path, c) in map {
                    let mut e = json!({"path": path, "operation": c["type"], "move_path": c["move_path"]});
                    for k in ["unified_diff", "content"] {
                        if let Some(s) = c[k].as_str() {
                            let (b, tr) = bound(s, MAX_ARTIFACT);
                            e[k] = json!(b);
                            e["truncated"] = json!(tr);
                        }
                    }
                    changes.push(e);
                }
            }
            changes.sort_by_key(|c| c["path"].as_str().unwrap_or("").to_owned());
            out.events.push(ev("file.edit.completed", format!("file-change:{id}"), at,
                json!({"native_item_id": id, "turn_id": turn, "status": item["status"], "reported": true, "changes": changes})));
        }
        "CommandExecution" => {
            let argv = item["command"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")).unwrap_or_default();
            let (cmd, tr) = bound(&argv, MAX_COMMAND);
            out.events.push(ev("command.completed", format!("command:{id}"), at,
                json!({"native_item_id": id, "turn_id": turn, "command": cmd, "command_truncated": tr, "cwd": item["cwd"],
                       "status": item["status"], "exit_code": item["exit_code"], "output_retained": false})));
        }
        other => out.skipped = Some(format!("item_completed/{other}")),
    }
}
