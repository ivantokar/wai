use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use wai::ingest::{import_file, Provider};
use wai::storage::Store;
use wai::git;

struct Env {
    _repo: tempfile::TempDir,
    _files: tempfile::TempDir,
    cwd: String,
    files: PathBuf,
    store: Store,
    wt: String,
}

fn setup(register: bool) -> Env {
    let repo = tempfile::tempdir().unwrap();
    let p = fs::canonicalize(repo.path()).unwrap();
    for a in [&["init", "-q", "-b", "main"][..], &["config", "user.email", "t@example.invalid"], &["config", "user.name", "T"]] {
        assert!(Command::new("git").current_dir(&p).args(a).status().unwrap().success());
    }
    fs::write(p.join("f"), "x").unwrap();
    for a in [&["add", "-A"][..], &["commit", "-qm", "b"]] {
        assert!(Command::new("git").current_dir(&p).args(a).status().unwrap().success());
    }
    let mut store = Store::open_in_memory().unwrap();
    let wt = if register { store.register(&git::locate(&p).unwrap(), true).unwrap().worktree_id } else { String::new() };
    let files = tempfile::tempdir().unwrap();
    Env { cwd: p.to_string_lossy().into_owned(), files: files.path().to_path_buf(), _files: files, _repo: repo, store, wt }
}

fn fixture(env: &Env, provider: &str, name: &str) -> PathBuf {
    let raw = fs::read_to_string(format!("tests/fixtures/{provider}/{name}.jsonl")).unwrap();
    let out = env.files.join(format!("{provider}-{name}.jsonl"));
    fs::write(&out, raw.replace("__FX_CWD__", &env.cwd)).unwrap();
    out
}

fn imp(e: &mut Env, p: Provider, prov: &str, name: &str) -> wai::ingest::Report {
    let f = fixture(e, prov, name);
    import_file(&mut e.store, p, &f).unwrap()
}

fn events(env: &Env) -> Vec<(String, String, Value)> {
    env.store.event_rows(None).unwrap().into_iter().map(|(k, e, p)| (k, e, serde_json::from_str(&p).unwrap())).collect()
}
fn of_kind<'a>(ev: &'a [(String, String, Value)], k: &str) -> Vec<&'a Value> {
    ev.iter().filter(|e| e.0 == k).map(|e| &e.2).collect()
}

#[test]
fn codex_direct_edit_is_extracted_with_intent_result_and_prompt() {
    let mut e = setup(true);
    let f = fixture(&e, "codex", "f01");
    let r = import_file(&mut e.store, Provider::Codex, &f).unwrap();
    assert!(r.diagnostics.is_empty(), "{:?}", r.diagnostics);
    let ev = events(&e);
    assert_eq!(of_kind(&ev, "message.user")[0]["text"], "In src/calc.py, add a type annotation (a: int, b: int) -> int to the add function using apply_patch. Change nothing else.");
    let req = of_kind(&ev, "file.edit.requested");
    assert_eq!(req.len(), 1);
    assert_eq!(req[0]["targets"][0]["path"], "src/calc.py");
    assert_eq!(req[0]["targets"][0]["operation"], "modify");
    let done = of_kind(&ev, "file.edit.completed");
    assert_eq!(done.len(), 1);
    let ch = &done[0]["changes"][0];
    assert_eq!(ch["operation"], "update");
    assert!(ch["unified_diff"].as_str().unwrap().contains("+def add(a: int, b: int) -> int:"));
    assert_eq!(done[0]["reported"], true);
    // exact exit code of the read-only commands is preserved, output is not retained
    assert!(of_kind(&ev, "command.completed").iter().all(|c| c["exit_code"] == 0 && c["output_retained"] == false));
    // developer/system/instruction text must never be stored
    assert!(!e.store.event_rows(None).unwrap().iter().any(|r| r.2.contains("You are Codex")));
}

#[test]
fn codex_multi_target_and_shell_exit_code() {
    let mut e = setup(true);
    imp(&mut e, Provider::Codex, "codex", "f02");
    let ev = events(&e);
    let targets: Vec<(String, String)> = of_kind(&ev, "file.edit.requested")
        .iter()
        .flat_map(|v| v["targets"].as_array().into_iter().flatten().map(|t| (t["operation"].as_str().unwrap().to_owned(), t["path"].as_str().unwrap().to_owned())).collect::<Vec<_>>())
        .collect();
    assert!(targets.contains(&("add".into(), "src/new.py".into())));
    assert!(targets.contains(&("delete".into(), "src/old.txt".into())));
    assert!(targets.contains(&("modify".into(), "src/util.py".into())));
    let ops: Vec<String> = of_kind(&ev, "file.edit.completed").iter().flat_map(|d| d["changes"].as_array().unwrap().iter().map(|c| c["operation"].as_str().unwrap().to_owned())).collect();
    assert!(ops.contains(&"add".into()) && ops.contains(&"delete".into()) && ops.contains(&"update".into()));

    let mut e = setup(true);
    imp(&mut e, Provider::Codex, "codex", "f04");
    let ev = events(&e);
    assert!(of_kind(&ev, "command.completed").iter().any(|c| c["exit_code"] == 3));
    assert!(of_kind(&ev, "file.edit.completed").is_empty(), "shell writes have no edit record");
}

#[test]
fn claude_edit_write_denial_and_exit_code() {
    let mut e = setup(true);
    let r = imp(&mut e, Provider::Claude, "claude", "f01");
    assert!(r.diagnostics.is_empty());
    let ev = events(&e);
    let done = of_kind(&ev, "file.edit.completed");
    assert_eq!(done.len(), 1);
    assert_eq!(done[0]["structured_patch"][0]["lines"][1], "+def add(a: int, b: int) -> int:");
    assert_eq!(of_kind(&ev, "message.user").len(), 1);
    assert_eq!(of_kind(&ev, "file.edit.requested")[0]["targets"][0]["rel_path"], "src/calc.py");

    let mut e = setup(true);
    imp(&mut e, Provider::Claude, "claude", "f02");
    let ev = events(&e);
    let kinds: Vec<&str> = of_kind(&ev, "file.edit.completed").iter().map(|d| d["write_kind"].as_str().unwrap()).collect();
    assert!(kinds.contains(&"create") && kinds.contains(&"update"), "{kinds:?}");
    let create = of_kind(&ev, "file.edit.completed").into_iter().find(|d| d["write_kind"] == "create").unwrap();
    assert_eq!(create["structured_patch"].as_array().unwrap().len(), 0, "empty patch must stay empty, not become a diff");

    let mut e = setup(true);
    imp(&mut e, Provider::Claude, "claude", "f03");
    let ev = events(&e);
    assert!(of_kind(&ev, "tool.completed").iter().any(|c| c["outcome"] == "denied"));
    assert!(of_kind(&ev, "file.edit.completed").is_empty());

    let mut e = setup(true);
    imp(&mut e, Provider::Claude, "claude", "f04");
    let ev = events(&e);
    let t = of_kind(&ev, "tool.completed").into_iter().find(|c| c["exit_code"] == 3).expect("exit code 3");
    assert_eq!(t["exit_code_source"], "error_text");
}

#[test]
fn dynamic_apply_patch_argument_yields_unknown_targets_not_guesses() {
    let mut e = setup(true);
    imp(&mut e, Provider::Codex, "codex", "f02");
    let ev = events(&e);
    let reqs = of_kind(&ev, "file.edit.requested");
    assert!(reqs.iter().any(|r| r["reason"] == "dynamic_patch_argument" && r["targets"].is_null()));
    assert!(reqs.iter().any(|r| r["targets"][0]["path"] == "src/util.py")); // const result = await ...; wrapper variant
}

#[test]
fn repeated_import_does_not_duplicate() {
    let mut e = setup(true);
    let f = fixture(&e, "codex", "f02");
    let first = import_file(&mut e.store, Provider::Codex, &f).unwrap();
    let n = e.store.count("events").unwrap();
    assert!(first.events_new as i64 == n && n > 0);
    let second = import_file(&mut e.store, Provider::Codex, &f).unwrap();
    assert_eq!((second.records_seen, second.events_new), (0, 0));
    assert_eq!(e.store.count("events").unwrap(), n);
}

#[test]
fn growing_file_resumes_from_checkpoint_and_equals_fresh_import() {
    let mut e = setup(true);
    let raw = fs::read_to_string(fixture(&e, "codex", "f05")).unwrap();
    let lines: Vec<&str> = raw.lines().collect();
    let part = e.files.join("grow.jsonl");
    fs::write(&part, lines[..10].join("\n") + "\n" + &lines[10][..20]).unwrap(); // trailing partial line
    let r1 = import_file(&mut e.store, Provider::Codex, &part).unwrap();
    assert_eq!(r1.records_seen, 10, "partial last line must not be committed");
    fs::write(&part, raw.clone()).unwrap();
    let r2 = import_file(&mut e.store, Provider::Codex, &part).unwrap();
    assert_eq!(r1.records_seen + r2.records_seen, lines.len() as u64);
    assert!(!r2.generation_reset);
    let grown = e.store.event_rows(None).unwrap();

    let mut fresh = setup(true);
    let whole = fresh.files.join("whole.jsonl");
    fs::write(&whole, raw.replace(&e.cwd, &fresh.cwd)).unwrap();
    import_file(&mut fresh.store, Provider::Codex, &whole).unwrap();
    let norm = |v: Vec<(String, String, String)>, cwd: &str| v.into_iter().map(|(k, x, p)| (k, x, p.replace(cwd, "CWD"))).collect::<Vec<_>>();
    assert_eq!(norm(grown, &e.cwd), norm(fresh.store.event_rows(None).unwrap(), &fresh.cwd));
}

#[test]
fn truncated_or_replaced_file_starts_a_new_generation() {
    let mut e = setup(true);
    let f = fixture(&e, "claude", "f01");
    import_file(&mut e.store, Provider::Claude, &f).unwrap();
    let before = e.store.count("events").unwrap();
    let raw = fs::read_to_string(&f).unwrap();
    let first = raw.lines().next().unwrap().to_string() + "\n"; // replaced by a shorter, different file
    fs::write(&f, first).unwrap();
    let r = import_file(&mut e.store, Provider::Claude, &f).unwrap();
    assert!(r.generation_reset);
    assert!(e.store.count("events").unwrap() >= before, "old observations are preserved");
    assert_eq!(e.store.count("source_streams").unwrap(), 2);
}

#[test]
fn unauthorized_scope_stores_no_content_and_late_authorization_imports() {
    let mut e = setup(false);
    let f = fixture(&e, "codex", "f01");
    let r = import_file(&mut e.store, Provider::Codex, &f).unwrap();
    assert!(r.stalled_unauthorized_at.is_some());
    assert_eq!((e.store.count("events").unwrap(), e.store.count("source_records").unwrap()), (0, 0));
    e.store.register(&git::locate(Path::new(&e.cwd)).unwrap(), true).unwrap();
    let r = import_file(&mut e.store, Provider::Codex, &f).unwrap();
    assert!(r.stalled_unauthorized_at.is_none());
    assert!(e.store.count("events").unwrap() > 0);
}

#[test]
fn malformed_records_become_diagnostics_not_failures() {
    let mut e = setup(true);
    let raw = fs::read_to_string(fixture(&e, "claude", "f01")).unwrap();
    let f = e.files.join("bad.jsonl");
    let mut lines: Vec<&str> = raw.lines().collect();
    lines.insert(1, "{ not json");
    fs::write(&f, lines.join("\n") + "\n").unwrap();
    let r = import_file(&mut e.store, Provider::Claude, &f).unwrap();
    assert_eq!(r.diagnostics.len(), 1);
    assert_eq!(r.diagnostics[0].kind, "malformed_json");
    assert!(of_kind(&events(&e), "file.edit.completed").len() == 1);
}

#[test]
fn guardian_sidechain_sessions_contribute_no_edit_evidence() {
    let mut e = setup(true);
    let line1 = serde_json::json!({"type":"session_meta","payload":{"id":"g-1","cwd":e.cwd,"thread_source":"guardian_review","parent_thread_id":"p-1","source":{"subagent":{"other":"guardian"}}}});
    let line2 = serde_json::json!({"type":"event_msg","payload":{"type":"item_completed","turn_id":"t","item":{"type":"FileChange","id":"x","status":"completed","changes":{}}}});
    let f = e.files.join("guardian.jsonl");
    fs::write(&f, format!("{line1}\n{line2}\n")).unwrap();
    import_file(&mut e.store, Provider::Codex, &f).unwrap();
    let ev = events(&e);
    assert_eq!(ev.len(), 1);
    assert_eq!(ev[0].0, "session.started");
    assert_eq!(ev[0].2["sidechain"], true);
    let _ = &e.wt;
}
