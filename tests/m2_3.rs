use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use wai::capture::{capture, drain, install, uninstall, Outcome};
use wai::git;
use wai::ingest::{import_file, Provider};
use wai::provenance::inspect;
use wai::storage::Store;

const CALC: &str = "def add(a, b):\n    return a + b\n\n\ndef sub(a, b):\n    return a - b\n\n\ndef mul(a, b):\n    return a * b\n";

struct Env {
    _repo: tempfile::TempDir,
    data: tempfile::TempDir,
    top: PathBuf,
    wt: String,
}

fn setup(live: bool) -> Env {
    let repo = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(repo.path()).unwrap();
    for a in [&["init", "-q", "-b", "main"][..], &["config", "user.email", "t@example.invalid"], &["config", "user.name", "T"]] {
        assert!(Command::new("git").current_dir(&top).args(a).status().unwrap().success());
    }
    fs::create_dir_all(top.join("src")).unwrap();
    fs::write(top.join("src/calc.py"), CALC).unwrap();
    for a in [&["add", "-A"][..], &["commit", "-qm", "b"]] {
        assert!(Command::new("git").current_dir(&top).args(a).status().unwrap().success());
    }
    let data = tempfile::tempdir().unwrap();
    let mut s = Store::open(data.path()).unwrap();
    let wt = s.register(&git::locate(&top).unwrap(), true).unwrap().worktree_id;
    if live {
        s.set_live_capture(&wt, true).unwrap();
    }
    Env { _repo: repo, data, top, wt }
}

fn hook_lines(top: &Path) -> Vec<Vec<u8>> {
    fs::read_to_string("tests/fixtures/hooks/claude-edit.jsonl").unwrap().replace("__FX_CWD__", &top.to_string_lossy()).lines().map(|l| l.as_bytes().to_vec()).collect()
}

#[test]
fn real_claude_hook_payloads_are_captured_drained_and_attributed() {
    let e = setup(true);
    for l in hook_lines(&e.top) {
        assert_eq!(capture(e.data.path(), Provider::Claude, &l), Outcome::Stored);
    }
    assert_eq!(capture(e.data.path(), Provider::Claude, &hook_lines(&e.top)[0]), Outcome::Duplicate);
    let mut s = Store::open(e.data.path()).unwrap();
    assert_eq!(s.count("inbox").unwrap(), 3);
    assert_eq!(drain(&mut s, 100).unwrap(), 3);
    assert_eq!(s.count("inbox").unwrap(), 0, "acknowledged rows are removed atomically");
    assert_eq!(drain(&mut s, 100).unwrap(), 0);
    let rows = s.events_detailed(&e.wt).unwrap();
    assert!(rows.iter().any(|r| r.kind == "message.user" && r.payload["source_mode"] == "hook"));
    assert!(rows.iter().any(|r| r.kind == "file.edit.completed" && r.payload["structured_patch"].is_array()));
    // the edit made in the fixture: 'return a - b' -> 'return b - a'
    fs::write(e.top.join("src/calc.py"), CALC.replace("return a - b", "return b - a")).unwrap();
    let c = inspect(&s, &e.wt, &e.top).unwrap();
    let f = c.files.iter().find(|f| f.path == "src/calc.py").unwrap();
    let attr = f.hunks[0].claims.iter().find(|c| c.claim == "current_attribution").expect("hook evidence attributes the hunk");
    assert_eq!((attr.status, attr.rule), ("inferred", "CP-03"));
    assert!(attr.prompt.as_deref().unwrap().contains("Edit tool"));
}

#[test]
fn hook_and_transcript_observations_of_one_action_are_corroboration_not_two_edits() {
    let e = setup(true);
    for l in hook_lines(&e.top) {
        capture(e.data.path(), Provider::Claude, &l);
    }
    let mut s = Store::open(e.data.path()).unwrap();
    drain(&mut s, 100).unwrap();
    // a transcript recording the same tool call (same native id and patch) with its own source record
    let post: Value = serde_json::from_slice(&hook_lines(&e.top)[2]).unwrap();
    let hook_id = post["tool_use_id"].as_str().unwrap().to_string();
    let cwd = e.top.to_string_lossy().to_string();
    let sid = post["session_id"].as_str().unwrap().to_string(); // a hook and its transcript share one session id
    let user = json!({"type":"user","cwd":cwd,"uuid":"u1","sessionId":sid,"message":{"role":"user","content":"Use the Edit tool to change it."}});
    let asst = json!({"type":"assistant","cwd":cwd,"uuid":"a1","sessionId":sid,"message":{"role":"assistant","content":[{"type":"tool_use","id":hook_id,"name":"Edit","input":{"file_path":post["tool_input"]["file_path"]}}]}});
    let res = json!({"type":"user","cwd":cwd,"uuid":"u2","sessionId":sid,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":hook_id,"content":"ok"}]},
        "toolUseResult": {"filePath": post["tool_response"]["filePath"], "structuredPatch": post["tool_response"]["structuredPatch"], "originalFile":"x","userModified":false}});
    let tr = format!("{user}\n{asst}\n{res}\n");
    let f = e.data.path().join("t.jsonl");
    fs::write(&f, tr).unwrap();
    let mut s2 = Store::open(e.data.path()).unwrap();
    import_file(&mut s2, Provider::Claude, &f).unwrap();
    fs::write(e.top.join("src/calc.py"), CALC.replace("return a - b", "return b - a")).unwrap();
    let c = inspect(&s2, &e.wt, &e.top).unwrap();
    let h = &c.files.iter().find(|f| f.path == "src/calc.py").unwrap().hunks[0];
    let a = h.claims.iter().find(|c| c.claim == "current_attribution").unwrap();
    assert!(a.evidence.len() >= 2, "both observations keep their source reference");
    assert!(a.reasons.contains(&"corroborated_by_multiple_observations"), "{:?}", a.reasons);
    assert!(!a.reasons.contains(&"multiple_compatible_contributions"), "same action must not look like two contributors");
}

#[test]
fn capture_is_scoped_bounded_and_never_stores_secrets_bodies() {
    let e = setup(false); // history registered, live capture NOT enabled
    let line = &hook_lines(&e.top)[1];
    assert_eq!(capture(e.data.path(), Provider::Claude, line), Outcome::Ignored("unauthorized_scope"));
    let mut s = Store::open(e.data.path()).unwrap();
    s.set_live_capture(&e.wt, true).unwrap();
    assert_eq!(capture(e.data.path(), Provider::Claude, b"{ nope"), Outcome::Ignored("malformed"));
    assert_eq!(capture(e.data.path(), Provider::Claude, &vec![b' '; 2 * 1024 * 1024]), Outcome::Ignored("oversize"));
    let outside = json!({"hook_event_name":"PreToolUse","cwd":"/tmp","tool_name":"Edit","tool_use_id":"x"}).to_string();
    assert_eq!(capture(e.data.path(), Provider::Claude, outside.as_bytes()), Outcome::Ignored("unauthorized_scope"));
    let other = json!({"hook_event_name":"Notification","cwd":e.top}).to_string();
    assert_eq!(capture(e.data.path(), Provider::Claude, other.as_bytes()), Outcome::Ignored("unsupported_event"));
    let secret = json!({"hook_event_name":"PostToolUse","cwd":e.top,"tool_name":"Read","tool_use_id":"r1","session_id":"s",
        "tool_input":{"file_path":"x"},"tool_response":{"file":{"content":"API_KEY=hunter2"}},"env":{"TOKEN":"abc"},"model":"m"}).to_string();
    assert_eq!(capture(e.data.path(), Provider::Claude, secret.as_bytes()), Outcome::Stored);
    drain(&mut s, 10).unwrap();
    let all: String = s.event_rows(None).unwrap().into_iter().map(|r| r.2).collect();
    assert!(!all.contains("hunter2") && !all.contains("abc"), "tool output bodies and env are never persisted");
}

#[test]
fn clearing_a_worktree_discards_pending_captures_and_pause_stops_new_ones() {
    let e = setup(true);
    for l in hook_lines(&e.top) {
        capture(e.data.path(), Provider::Claude, &l);
    }
    let mut s = Store::open(e.data.path()).unwrap();
    assert_eq!(s.count("inbox").unwrap(), 3);
    s.clear_worktree(&e.wt).unwrap();
    assert_eq!(s.count("inbox").unwrap(), 0);
    assert_eq!(drain(&mut s, 10).unwrap(), 0);
    // revoked live capture: a replaced/stale row from an older generation is never imported
    s.inbox_insert("old", "claude-code", &e.wt, 1, "{\"hook_event_name\":\"UserPromptSubmit\",\"prompt\":\"stale\"}").unwrap();
    assert_eq!(drain(&mut s, 10).unwrap(), 0);
    assert_eq!(s.count("events").unwrap(), 0);
}

#[test]
fn capture_without_a_database_is_dropped_quietly() {
    let d = tempfile::tempdir().unwrap();
    let line = json!({"hook_event_name":"PreToolUse","cwd":"/x","tool_name":"Edit"}).to_string();
    assert!(matches!(capture(&d.path().join("missing"), Provider::Claude, line.as_bytes()), Outcome::Dropped(_)));
}

#[test]
fn concurrent_captures_and_drain_lose_nothing() {
    let e = setup(true);
    let root = e.data.path().to_path_buf();
    let top = e.top.clone();
    let mut handles = Vec::new();
    for t in 0..4 {
        let (root, top) = (root.clone(), top.clone());
        handles.push(std::thread::spawn(move || {
            let mut stored = 0;
            for i in 0..25 {
                let p = json!({"hook_event_name":"UserPromptSubmit","cwd":top,"session_id":"s","prompt_id":format!("p{t}-{i}"),"prompt":format!("prompt {t} {i}")}).to_string();
                match capture(&root, Provider::Claude, p.as_bytes()) {
                    Outcome::Stored => stored += 1,
                    Outcome::Dropped(_) => {} // bounded contention may drop; counted below
                    other => panic!("{other:?}"),
                }
            }
            stored
        }));
    }
    let drainer = {
        let root = root.clone();
        std::thread::spawn(move || {
            let mut s = Store::open(&root).unwrap();
            let mut n = 0;
            for _ in 0..20 {
                n += drain(&mut s, 50).unwrap_or(0);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            n
        })
    };
    let stored: usize = handles.into_iter().map(|h| h.join().unwrap()).sum();
    let mut drained = drainer.join().unwrap();
    let mut s = Store::open(&root).unwrap();
    drained += drain(&mut s, 1000).unwrap();
    assert_eq!(drained, stored, "every stored capture is drained exactly once");
    assert_eq!(s.count("inbox").unwrap(), 0);
    assert_eq!(s.event_rows(None).unwrap().len(), stored);
    assert!(stored >= 50, "contention must not make capture mostly fail (stored {stored}/100)");
}

#[test]
fn hook_install_is_explicit_idempotent_and_reversible() {
    let d = tempfile::tempdir().unwrap();
    let cfg = d.path().join("settings.json");
    let original = json!({"model": "x", "hooks": {"PostToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "other-tool hook"}]}], "SessionStart": [{"hooks": [{"type": "command", "command": "keep-me"}]}]}});
    fs::write(&cfg, serde_json::to_vec_pretty(&original).unwrap()).unwrap();
    assert_eq!(install(&cfg, "/opt/o'wai/wai", "claude").unwrap(), 4);
    assert_eq!(install(&cfg, "/opt/o'wai/wai", "claude").unwrap(), 0, "idempotent");
    let after: Value = serde_json::from_slice(&fs::read(&cfg).unwrap()).unwrap();
    assert_eq!(after["model"], "x");
    assert_eq!(after["hooks"]["SessionStart"], original["hooks"]["SessionStart"]);
    assert_eq!(after["hooks"]["PostToolUse"].as_array().unwrap().len(), 2);
    let cmd = after["hooks"]["PreToolUse"][0]["hooks"][0]["command"].as_str().unwrap();
    assert!(cmd.starts_with("WAI_HOOK=1 '/opt/o'\\''wai/wai' capture --provider claude"), "{cmd}");
    assert!(cfg.with_extension("wai-backup").exists(), "original preserved");
    assert_eq!(uninstall(&cfg).unwrap(), 4);
    let restored: Value = serde_json::from_slice(&fs::read(&cfg).unwrap()).unwrap();
    assert_eq!(restored, original, "uninstall restores exactly the foreign configuration");
}

#[test]
fn hook_install_refuses_invalid_config_and_missing_file_is_created() {
    let d = tempfile::tempdir().unwrap();
    let bad = d.path().join("bad.json");
    fs::write(&bad, "{ not json").unwrap();
    assert!(install(&bad, "wai", "claude").is_err());
    assert_eq!(fs::read_to_string(&bad).unwrap(), "{ not json", "untouched");
    let fresh = d.path().join("hooks.json");
    assert_eq!(install(&fresh, "wai", "codex").unwrap(), 4);
    assert_eq!(uninstall(&fresh).unwrap(), 4);
    assert_eq!(uninstall(&d.path().join("absent.json")).unwrap(), 0);
}

#[test]
fn real_codex_hook_payloads_are_accepted_and_do_not_forge_file_edits() {
    // Captured from codex-cli 0.178.0 (SessionStart, UserPromptSubmit, Pre/PostToolUse for Bash and apply_patch, Stop).
    let e = setup(true);
    let raw = fs::read_to_string("tests/fixtures/hooks/codex-apply-patch.jsonl").unwrap().replace("__FX_CWD__", &e.top.to_string_lossy());
    let mut stored = 0;
    for l in raw.lines() {
        match capture(e.data.path(), Provider::Codex, l.as_bytes()) {
            Outcome::Stored => stored += 1,
            Outcome::Ignored(_) | Outcome::Duplicate => {}
            Outcome::Dropped(m) => panic!("dropped: {m}"),
        }
    }
    assert!(stored >= 1);
    let mut s = Store::open(e.data.path()).unwrap();
    drain(&mut s, 100).unwrap();
    let rows = s.events_detailed(&e.wt).unwrap();
    assert!(rows.iter().any(|r| r.kind == "message.user" && r.payload["provider"] == "codex" && r.payload["source_mode"] == "hook"));
    // an apply_patch hook carries only the patch text and a shell-style result: it must not be stored as a reported file effect
    assert!(!rows.iter().any(|r| r.kind == "file.edit.completed"));
}
