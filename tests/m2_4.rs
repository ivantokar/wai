use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use wai::capture::{capture, drain, Outcome};
use wai::git;
use wai::ingest::{import_file, Provider};
use wai::redact::{scrub, scrub_value};
use wai::storage::Store;

struct Env {
    _repo: tempfile::TempDir,
    files: tempfile::TempDir,
    top: PathBuf,
    store: Store,
    wt: String,
    project: String,
}

fn setup() -> Env {
    let repo = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(repo.path()).unwrap();
    for a in [&["init", "-q", "-b", "main"][..], &["config", "user.email", "t@example.invalid"], &["config", "user.name", "T"]] {
        assert!(Command::new("git").current_dir(&top).args(a).status().unwrap().success());
    }
    fs::write(top.join("f"), "x").unwrap();
    for a in [&["add", "-A"][..], &["commit", "-qm", "b"]] {
        assert!(Command::new("git").current_dir(&top).args(a).status().unwrap().success());
    }
    let mut store = Store::open_in_memory().unwrap();
    let r = store.register(&git::locate(&top).unwrap(), true).unwrap();
    Env { _repo: repo, files: tempfile::tempdir().unwrap(), top, store, wt: r.worktree_id, project: r.project_id }
}

fn import(e: &mut Env, p: &str, n: &str) -> wai::ingest::Report {
    let raw = fs::read_to_string(format!("tests/fixtures/{p}/{n}.jsonl")).unwrap();
    let f = e.files.path().join(format!("{p}-{n}.jsonl"));
    fs::write(&f, raw.replace("__FX_CWD__", &e.top.to_string_lossy())).unwrap();
    import_file(&mut e.store, if p == "codex" { Provider::Codex } else { Provider::Claude }, &f).unwrap()
}

#[test]
fn scrub_removes_common_secret_shapes_and_keeps_ordinary_text() {
    let cases = [
        ("export AWS=AKIAIOSFODNN7EXAMPLE now", "AKIAIOSFODNN7EXAMPLE"),
        ("token ghp_abcdefghijklmnopqrstuvwxyz0123456789", "ghp_abcdef"),
        ("key sk-ant-api03-abcdefghijklmnopqrstu", "abcdefghijklmnopqrstu"),
        ("curl -H 'Authorization: Bearer abcdef1234567890xyz' https://x", "abcdef1234567890xyz"),
        ("DB_PASSWORD=correcthorsebattery\nOK=1\n", "correcthorsebattery"),
        ("api_key: \"s3cr3tvalue9999\"", "s3cr3tvalue9999"),
        ("-----BEGIN RSA PRIVATE KEY-----\nMIIBOgIBAAJBAKj34GkxFhD90vcNLYLInFEX6Ppy1tPf9Cnzj4p4WGeKLs1Pt8Qu\n-----END RSA PRIVATE KEY-----\nafter", "MIIBOgIBAAJBAKj34"),
    ];
    for (input, secret) in cases {
        let (out, n) = scrub(input);
        assert!(!out.contains(secret), "{input} -> {out}");
        assert!(n >= 1 && out.contains("[REDACTED"), "{out}");
    }
    for ok in ["def add(a, b):\n    return a + b\n", "git status --short", "password reset flow docs", "x = 1", "the token count is 5"] {
        assert_eq!(scrub(ok), (ok.to_string(), 0), "false positive on {ok}");
    }
    let mut v = json!({"path": "src/sk-aaaaaaaaaaaaaaaaaaaa.rs", "text": "use AKIAIOSFODNN7EXAMPLE", "n": [{"command": "TOKEN=abcdefgh12345678"}]});
    assert_eq!(scrub_value(&mut v, None), 2);
    assert_eq!(v["path"], "src/sk-aaaaaaaaaaaaaaaaaaaa.rs", "paths are identity, never rewritten");
}

#[test]
fn secrets_in_history_and_hooks_never_reach_the_database() {
    let mut e = setup();
    let secret_prompt = "Deploy with key AKIAIOSFODNN7EXAMPLE and DB_PASSWORD=hunter2hunter2";
    let line = json!({"type":"user","cwd":e.top,"uuid":"u1","sessionId":"s","message":{"role":"user","content":secret_prompt}});
    let f = e.files.path().join("s.jsonl");
    fs::write(&f, format!("{line}\n")).unwrap();
    import_file(&mut e.store, Provider::Claude, &f).unwrap();
    // live capture of a command containing a token
    e.store.set_live_capture(&e.wt, true).unwrap();
    let root = tempfile::tempdir().unwrap();
    let mut disk = Store::open(root.path()).unwrap();
    let wt = disk.register(&git::locate(&e.top).unwrap(), true).unwrap().worktree_id;
    disk.set_live_capture(&wt, true).unwrap();
    let hook = json!({"hook_event_name":"PreToolUse","cwd":e.top,"tool_name":"Bash","tool_use_id":"t1","session_id":"s","tool_input":{"command":"curl -H 'Authorization: Bearer abcdef1234567890xyz' x"}}).to_string();
    assert_eq!(capture(root.path(), Provider::Claude, hook.as_bytes()), Outcome::Stored);
    // the raw inbox row is already redacted (before drain)
    let raw = Command::new("sqlite3").arg(root.path().join("wai.sqlite3")).arg("select payload from inbox").output();
    if let Ok(o) = raw {
        assert!(!String::from_utf8_lossy(&o.stdout).contains("abcdef1234567890xyz"));
    }
    drain(&mut disk, 10).unwrap();
    for store in [&e.store, &disk] {
        let all: String = store.event_rows(None).unwrap().into_iter().map(|r| r.2).collect();
        for secret in ["AKIAIOSFODNN7EXAMPLE", "hunter2hunter2", "abcdef1234567890xyz"] {
            assert!(!all.contains(secret), "{secret} leaked");
        }
        assert!(all.contains("REDACTED"));
    }
}

#[test]
fn clear_deletes_content_disables_collection_and_does_not_resurrect_history() {
    let mut e = setup();
    import(&mut e, "codex", "f01");
    assert!(e.store.count("events").unwrap() > 0);
    e.store.clear_worktree(&e.wt).unwrap();
    assert_eq!((e.store.count("events").unwrap(), e.store.count("source_records").unwrap(), e.store.count("source_checkpoints").unwrap(), e.store.count("source_streams").unwrap()), (0, 0, 0, 0));
    assert_eq!(e.store.count("worktrees").unwrap(), 1, "registration is kept");
    // a later import must not bring the data back
    let r = import(&mut e, "codex", "f01");
    assert!(r.stalled_unauthorized_at.is_some());
    assert_eq!(e.store.count("events").unwrap(), 0);
    // explicit re-enable imports the COMPLETE history again (checkpoints were purged)
    e.store.set_collect_history(&e.wt, true).unwrap();
    let r = import(&mut e, "codex", "f01");
    assert!(r.stalled_unauthorized_at.is_none());
    assert!(e.store.count("events").unwrap() > 0);
}

#[test]
fn pause_stops_history_and_live_capture_and_resume_restores_without_loss() {
    let mut e = setup();
    let first = import(&mut e, "claude", "f01");
    assert!(first.events_new > 0);
    e.store.set_paused(&e.wt, true).unwrap();
    let paused = import(&mut e, "claude", "f02");
    assert!(paused.stalled_unauthorized_at.is_some());
    assert_eq!(e.store.authorized_worktrees().unwrap().len(), 0);
    assert!(e.store.live_scope(&e.top).unwrap().is_none());
    e.store.set_paused(&e.wt, false).unwrap();
    assert!(import(&mut e, "claude", "f02").events_new > 0);
}

#[test]
fn remove_deletes_everything_for_the_checkout_and_keeps_other_projects_and_groups() {
    let mut e = setup();
    import(&mut e, "claude", "f01");
    e.store.create_group("g").unwrap();
    e.store.add_to_group("g", &e.project).unwrap();
    // a second, unrelated project keeps its data
    let other = setup();
    let mut s = e.store;
    let o = s.register(&git::locate(&other.top).unwrap(), true).unwrap();
    s.add_to_group("g", &o.project_id).unwrap();
    s.remove_worktree(&e.wt).unwrap();
    assert_eq!(s.count("projects").unwrap(), 1);
    assert_eq!(s.count("events").unwrap(), 0);
    assert_eq!(s.groups().unwrap(), vec![("g".to_string(), vec![o.project_id])], "group survives, membership of the removed project is gone");
}

#[test]
fn inbox_is_bounded() {
    let e = setup();
    let root = tempfile::tempdir().unwrap();
    let mut s = Store::open(root.path()).unwrap();
    let wt = s.register(&git::locate(&e.top).unwrap(), true).unwrap().worktree_id;
    s.set_live_capture(&wt, true).unwrap();
    for i in 0..wai::capture::MAX_INBOX {
        s.inbox_insert(&format!("c{i}"), "claude-code", &wt, 1, "{}").unwrap();
    }
    let hook = json!({"hook_event_name":"UserPromptSubmit","cwd":e.top,"prompt":"hi","prompt_id":"p"}).to_string();
    assert_eq!(capture(root.path(), Provider::Claude, hook.as_bytes()), Outcome::Ignored("inbox_full"));
}

#[test]
fn recorded_terminal_escapes_are_neutralized_in_plain_output() {
    assert_eq!(wai::render::safe("a\u{1b}[31mred\u{7}"), "a\u{fffd}[31mred\u{fffd}");
}
