//! Codex AgentMessage items become searchable agent statements (real item shape, codex-cli 0.178.0).
use std::fs;
use std::process::Command;
use wai::git;
use wai::ingest::{import_file, Provider};
use wai::search::Query;
use wai::storage::Store;

#[test]
fn codex_agent_messages_are_stored_redacted_and_searchable_and_reasoning_is_not() {
    let d = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(d.path()).unwrap();
    for a in [&["init", "-q", "-b", "main"][..], &["config", "user.email", "t@example.invalid"], &["config", "user.name", "T"]] {
        assert!(Command::new("git").current_dir(&top).args(a).status().unwrap().success());
    }
    fs::write(top.join("a"), "x").unwrap();
    for a in [&["add", "-A"][..], &["commit", "-qm", "b"]] {
        assert!(Command::new("git").current_dir(&top).args(a).status().unwrap().success());
    }
    let base = fs::read_to_string("tests/fixtures/codex/f01.jsonl").unwrap().replace("__FX_CWD__", &top.to_string_lossy());
    let item = |id: &str, ty: &str, content: serde_json::Value| {
        serde_json::to_string(&serde_json::json!({"timestamp":"2026-12-19T18:49:00.000Z","type":"event_msg","payload":{"type":"item_completed","turn_id":"t1","item":{"type":ty,"id":id,"content":content}}})).unwrap()
    };
    let extra = [
        item("msg_1", "AgentMessage", serde_json::json!([{"type":"Text","text":"I renamed the helper in the tokenizer. password=hunter2hunter2"},{"type":"Text","text":"Second part."}])),
        item("msg_2", "AgentMessage", serde_json::json!([])),
        item("rs_1", "Reasoning", serde_json::json!([{"type":"Text","text":"hidden chain of thought marker"}])),
    ]
    .join("\n");
    let files = tempfile::tempdir().unwrap();
    let f = files.path().join("agent.jsonl");
    fs::write(&f, format!("{}\n{extra}\n", base.trim_end())).unwrap();
    let mut s = Store::open_in_memory().unwrap();
    let wt = s.register(&git::locate(&top).unwrap(), true).unwrap().worktree_id;
    let r = import_file(&mut s, Provider::Codex, &f).unwrap();
    assert!(r.diagnostics.is_empty(), "{:?}", r.diagnostics);
    let ev = s.events_detailed(&wt).unwrap();
    let agent: Vec<_> = ev.iter().filter(|e| e.kind == "message.agent").collect();
    assert_eq!(agent.len(), 1, "empty statements are skipped");
    let text = agent[0].payload["text"].as_str().unwrap();
    assert!(text.contains("renamed the helper") && text.contains("Second part."));
    assert!(!text.contains("hunter2hunter2"), "redacted before persistence: {text}");
    assert!(!ev.iter().any(|e| e.payload.to_string().contains("hidden chain of thought")), "reasoning is never stored");
    // importing again changes nothing
    import_file(&mut s, Provider::Codex, &f).unwrap();
    assert_eq!(s.events_detailed(&wt).unwrap().iter().filter(|e| e.kind == "message.agent").count(), 1);
    // searchable as an agent statement
    let ids = vec![wt];
    s.index_pending(&ids).unwrap();
    let page = s.search(&ids, &Query { text: "renamed tokenizer".into(), field: Some("agent".into()), limit: 10, ..Default::default() }).unwrap();
    assert_eq!(page.hits.len(), 1);
    assert_eq!(page.hits[0].provider.as_deref(), Some("codex"));
    // every Codex event carries the native session id, so --session filters and graph membership work
    let sid = "01a28fa2-38ef-73d1-b9b6-a6e756d5c714";
    assert_eq!(page.hits[0].session.as_deref(), Some(sid));
    let by_session = s.search(&ids, &Query { text: "renamed".into(), session: Some(sid.into()), limit: 10, ..Default::default() }).unwrap();
    assert_eq!(by_session.hits.len(), 1);
    assert!(ev.iter().filter(|e| e.payload["provider"] == "codex").all(|e| e.payload["native_session_id"] == sid), "all codex events are stamped");
    assert!(s.search(&ids, &Query { text: "chain thought marker".into(), limit: 10, ..Default::default() }).unwrap().hits.is_empty());
}
