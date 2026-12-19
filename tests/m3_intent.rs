//! CP-07: a successful Edit request without a reported effect (subagent transcripts) may support an
//! *inferred* attribution from its intent, never an observed one, and only on an exact unique match.
use std::fs;
use std::path::Path;
use std::process::Command;
use wai::git;
use wai::ingest::{import_file, Provider};
use wai::provenance::{inspect, Comparison};
use wai::storage::Store;

fn g(top: &Path, args: &[&str]) {
    assert!(Command::new("git").current_dir(top).args(args).status().unwrap().success());
}

struct Env {
    _d: tempfile::TempDir,
    top: std::path::PathBuf,
    store: Store,
    wt: String,
}

fn env(initial: &str) -> Env {
    let d = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(d.path()).unwrap();
    g(&top, &["init", "-q", "-b", "main"]);
    g(&top, &["config", "user.email", "t@example.invalid"]);
    g(&top, &["config", "user.name", "T"]);
    fs::write(top.join("a.txt"), initial).unwrap();
    g(&top, &["add", "-A"]);
    g(&top, &["commit", "-qm", "b"]);
    let mut store = Store::open_in_memory().unwrap();
    let wt = store.register(&git::locate(&top).unwrap(), true).unwrap().worktree_id;
    Env { _d: d, top, store, wt }
}

/// Sidechain-shaped transcript: tool_use Edit, then a tool_result with NO toolUseResult.
fn transcript(top: &Path, old: &str, new: &str, is_error: bool, result: &str) -> String {
    let cwd = top.to_string_lossy();
    let l = |v: serde_json::Value| serde_json::to_string(&v).unwrap();
    [
        l(serde_json::json!({"type":"user","isSidechain":true,"cwd":cwd,"sessionId":"s1","uuid":"u1","timestamp":"2026-12-19T10:00:00Z","message":{"role":"user","content":"change a.txt"}})),
        l(serde_json::json!({"type":"assistant","isSidechain":true,"cwd":cwd,"sessionId":"s1","uuid":"u2","timestamp":"2026-12-19T10:00:01Z","message":{"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"Edit","input":{"file_path":top.join("a.txt"),"old_string":old,"new_string":new}}]}})),
        l(serde_json::json!({"type":"user","isSidechain":true,"cwd":cwd,"sessionId":"s1","uuid":"u3","timestamp":"2026-12-19T10:00:02Z","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","is_error":is_error,"content":result}]}})),
    ]
    .join("\n")
        + "\n"
}

fn run(e: &mut Env, old: &str, new: &str, is_error: bool, result: &str) -> Comparison {
    let f = e.top.join("..").join(format!("{}.jsonl", e.wt));
    fs::write(&f, transcript(&e.top, old, new, is_error, result)).unwrap();
    import_file(&mut e.store, Provider::Claude, &f).unwrap();
    inspect(&e.store, &e.wt, &e.top).unwrap()
}

fn claims(c: &Comparison) -> Vec<(String, String, String)> {
    c.files.iter().flat_map(|f| f.hunks.iter().flat_map(|h| h.claims.iter())).map(|c| (c.claim.to_string(), c.status.to_string(), c.rule.to_string())).collect()
}

#[test]
fn exact_intent_with_success_is_inferred_never_observed() {
    let mut e = env("one\ntwo\nthree\n");
    fs::write(e.top.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    // old/new carry unchanged context lines; only the real change must be compared
    let c = run(&mut e, "one\ntwo\nthree", "one\nTWO\nthree", false, "The file has been updated.");
    assert_eq!(claims(&c), vec![("current_attribution".into(), "inferred".into(), "CP-07".into())]);
    assert!(!claims(&c).iter().any(|(k, s, _)| k == "content_match" || s == "observed"));
    let prompt = c.files[0].hunks[0].claims[0].prompt.clone().unwrap();
    assert!(prompt.starts_with("[delegated by parent agent]"), "{prompt}");
    assert!(c.attempts.is_empty(), "an attempt that explains a hunk is not also listed as no-effect");
}

#[test]
fn failed_or_denied_requests_give_no_attribution() {
    for (err, text) in [(true, "<tool_use_error>File has not been read yet</tool_use_error>"), (true, "The user doesn't want to proceed")] {
        let mut e = env("one\ntwo\n");
        fs::write(e.top.join("a.txt"), "one\nTWO\n").unwrap();
        let c = run(&mut e, "two", "TWO", err, text);
        assert!(claims(&c).is_empty(), "{text}");
        assert!(c.files[0].hunks[0].unknown);
    }
}

#[test]
fn different_content_is_not_matched() {
    let mut e = env("one\ntwo\n");
    fs::write(e.top.join("a.txt"), "one\nSOMETHING ELSE\n").unwrap();
    let c = run(&mut e, "two", "TWO", false, "ok");
    assert!(claims(&c).is_empty());
}

#[test]
fn repeated_identical_change_is_ambiguous_not_attributed() {
    let mut e = env("x = 1\nkeep\nx = 1\n");
    fs::write(e.top.join("a.txt"), "x = 2\nkeep\nx = 2\n").unwrap();
    let c = run(&mut e, "x = 1", "x = 2", false, "ok");
    assert!(!claims(&c).iter().any(|(k, _, _)| k == "current_attribution"), "{:?}", claims(&c));
}
