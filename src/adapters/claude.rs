//! Claude Code session adapter (validated against Claude Code 2.1.353 fixtures, research/m0.1).
use super::{bound, ev, Parsed, MAX_ARTIFACT, MAX_COMMAND, MAX_PROMPT};
use serde_json::{json, Value};

#[derive(Default)]
pub struct State {
    pub cwd: Option<String>,
}

const EDIT_TOOLS: &[&str] = &["Edit", "Write", "MultiEdit", "NotebookEdit"];

fn family(name: &str) -> &'static str {
    match name {
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => "file_edit",
        "Read" | "Glob" | "Grep" => "file_read",
        "Bash" => "shell",
        n if n.starts_with("mcp__") => "mcp",
        _ => "other",
    }
}

fn exit_code(text: &str) -> Option<i64> {
    let i = text.find("Exit code ")? + "Exit code ".len();
    let digits: String = text[i..].chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

pub fn parse_line(v: &Value, st: &mut State) -> Parsed {
    let mut out = Parsed::default();
    if let Some(c) = v["cwd"].as_str() {
        st.cwd = Some(c.to_owned());
    }
    out.cwd = st.cwd.clone();
    let t = v["type"].as_str().unwrap_or("");
    let at = v["timestamp"].as_str().map(str::to_owned);
    let sidechain = v["isSidechain"].as_bool().unwrap_or(false);
    let session = &v["sessionId"];
    let uuid = v["uuid"].as_str().unwrap_or("");
    let content = &v["message"]["content"];
    match t {
        "user" => {
            if v["isMeta"].as_bool() == Some(true) {
                out.skipped = Some("user/meta".into());
                return out;
            }
            if let Some(s) = content.as_str() {
                let (text, tr) = bound(s, MAX_PROMPT);
                out.events.push(ev("message.user", format!("message:user:{uuid}"), at,
                    json!({"native_message_id": uuid, "native_session_id": session, "prompt_id": v["promptId"], "sidechain": sidechain, "text": text, "truncated": tr})));
                return out;
            }
            for b in content.as_array().map(Vec::as_slice).unwrap_or(&[]) {
                if b["type"].as_str() != Some("tool_result") {
                    continue;
                }
                let id = b["tool_use_id"].as_str().unwrap_or("");
                let is_error = b["is_error"].as_bool().unwrap_or(false);
                let tur = &v["toolUseResult"];
                let err_text = if is_error { tur.as_str().or_else(|| b["content"].as_str()).unwrap_or("") } else { "" };
                let outcome = if !is_error {
                    "succeeded"
                } else if err_text.contains("requested permissions") || err_text.contains("denied") {
                    "denied"
                } else {
                    "failed"
                };
                let (err, _) = bound(err_text, 2048);
                out.events.push(ev("tool.completed", format!("tool-result:{id}"), at.clone(),
                    json!({"tool_use_id": id, "native_session_id": session, "sidechain": sidechain, "outcome": outcome,
                           "error": if is_error { json!(err) } else { Value::Null },
                           "exit_code": exit_code(err_text), "exit_code_source": if exit_code(err_text).is_some() {"error_text"} else {"none"}})));
                if tur.is_object() && (tur.get("structuredPatch").is_some()) {
                    let (content_s, tr) = tur["content"].as_str().map_or((None, false), |s| {
                        let (b, tr) = bound(s, MAX_ARTIFACT);
                        (Some(b), tr)
                    });
                    out.events.push(ev("file.edit.completed", format!("edit-result:{id}"), at.clone(),
                        json!({"tool_use_id": id, "native_session_id": session, "sidechain": sidechain, "reported": true,
                               "file_path": tur["filePath"], "write_kind": tur["type"].as_str().unwrap_or("update"),
                               "structured_patch": tur["structuredPatch"], "user_modified": tur["userModified"],
                               "had_original_file": tur["originalFile"].is_string(), "content": content_s, "truncated": tr})));
                }
            }
        }
        "assistant" => {
            for (i, b) in content.as_array().map(Vec::as_slice).unwrap_or(&[]).iter().enumerate() {
                match b["type"].as_str().unwrap_or("") {
                    "tool_use" => {
                        let id = b["id"].as_str().unwrap_or("");
                        let name = b["name"].as_str().unwrap_or("");
                        out.events.push(ev("tool.requested", format!("tool-use:{id}"), at.clone(),
                            json!({"tool_use_id": id, "native_session_id": session, "sidechain": sidechain, "tool_name": name, "tool_family": family(name)})));
                        if EDIT_TOOLS.contains(&name) {
                            let inp = &b["input"];
                            let path = inp["file_path"].as_str().or_else(|| inp["notebook_path"].as_str());
                            let op = if name == "Write" { "write" } else { "modify" };
                            let mut intent = json!({});
                            for k in ["old_string", "new_string", "content"] {
                                if let Some(s) = inp[k].as_str() {
                                    let (b, tr) = bound(s, MAX_ARTIFACT);
                                    intent[k] = json!(b);
                                    if tr { intent["truncated"] = json!(true); }
                                }
                            }
                            out.events.push(ev("file.edit.requested", format!("edit-request:{id}"), at.clone(),
                                json!({"tool_use_id": id, "native_session_id": session, "sidechain": sidechain,
                                       "targets": [{"path": path, "operation": op}], "intent": intent})));
                        } else if name == "Bash" {
                            let (c, tr) = bound(b["input"]["command"].as_str().unwrap_or(""), MAX_COMMAND);
                            out.events.push(ev("command.requested", format!("command-request:{id}"), at.clone(),
                                json!({"tool_use_id": id, "native_session_id": session, "sidechain": sidechain, "command": c, "truncated": tr})));
                        }
                    }
                    "text" => {
                        let (text, tr) = bound(b["text"].as_str().unwrap_or(""), 16 * 1024);
                        out.events.push(ev("message.agent", format!("message:agent:{uuid}:{i}"), at.clone(),
                            json!({"native_message_id": uuid, "native_session_id": session, "sidechain": sidechain, "text": text, "truncated": tr})));
                    }
                    _ => {}
                }
            }
        }
        other => out.skipped = Some(other.to_owned()),
    }
    out
}
