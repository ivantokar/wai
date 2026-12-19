//! CP-08: shell commands that name a path as a write target are a file-level candidate, never an attribution.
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

fn env() -> Env {
    let d = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(d.path()).unwrap();
    g(&top, &["init", "-q", "-b", "main"]);
    g(&top, &["config", "user.email", "t@example.invalid"]);
    g(&top, &["config", "user.name", "T"]);
    fs::create_dir_all(top.join("sub")).unwrap();
    fs::write(top.join("a.txt"), "one\ntwo\n").unwrap();
    fs::write(top.join("sub/b.txt"), "x\n").unwrap();
    g(&top, &["add", "-A"]);
    g(&top, &["commit", "-qm", "b"]);
    let mut store = Store::open_in_memory().unwrap();
    let wt = store.register(&git::locate(&top).unwrap(), true).unwrap().worktree_id;
    Env { _d: d, top, store, wt }
}

fn bash(e: &mut Env, command: &str, is_error: bool, result: &str) -> Comparison {
    let cwd = e.top.to_string_lossy();
    let l = |v: serde_json::Value| serde_json::to_string(&v).unwrap();
    let t = [
        l(serde_json::json!({"type":"user","cwd":cwd,"sessionId":"s1","uuid":"u1","timestamp":"2026-12-19T10:00:00Z","message":{"role":"user","content":"do it"}})),
        l(serde_json::json!({"type":"assistant","cwd":cwd,"sessionId":"s1","uuid":"u2","timestamp":"2026-12-19T10:00:01Z","message":{"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":command}}]}})),
        l(serde_json::json!({"type":"user","cwd":cwd,"sessionId":"s1","uuid":"u3","timestamp":"2026-12-19T10:00:02Z","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","is_error":is_error,"content":result}]}})),
    ]
    .join("\n")
        + "\n";
    let f = e.top.join("..").join(format!("{}.jsonl", e.wt));
    fs::write(&f, t).unwrap();
    import_file(&mut e.store, Provider::Claude, &f).unwrap();
    inspect(&e.store, &e.wt, &e.top).unwrap()
}

fn cp08(c: &Comparison, path: &str) -> Option<Vec<&'static str>> {
    c.files.iter().find(|f| f.path == path)?.file_claims.iter().find(|c| c.rule == "CP-08").map(|c| c.reasons.clone())
}

fn never_attributed(c: &Comparison) {
    assert!(c.files.iter().all(|f| f.hunks.iter().all(|h| h.claims.iter().all(|c| c.status != "observed" && c.claim != "current_attribution"))));
}

#[test]
fn heredoc_and_redirect_writes_are_file_candidates_not_attribution() {
    let mut e = env();
    fs::write(e.top.join("a.txt"), "one\nTWO\n").unwrap();
    let c = bash(&mut e, "cat > a.txt <<'EOF'\none\nTWO\nEOF", false, "");
    assert_eq!(cp08(&c, "a.txt").unwrap(), vec!["shell_command_writes_path", "redirect"]);
    assert!(c.files[0].hunks[0].unknown, "the hunk itself stays unknown");
    never_attributed(&c);
}

#[test]
fn in_place_edit_absolute_path_and_new_untracked_file() {
    let mut e = env();
    fs::write(e.top.join("a.txt"), "one\nTWO\n").unwrap();
    let abs = e.top.join("a.txt");
    let c = bash(&mut e, &format!("sed -i '' 's/two/TWO/' {}", abs.display()), false, "");
    assert_eq!(cp08(&c, "a.txt").unwrap(), vec!["shell_command_writes_path", "in_place_edit"]);

    let mut e = env();
    fs::write(e.top.join("new.txt"), "hello\n").unwrap();
    let c = bash(&mut e, "echo hello > new.txt", false, "");
    assert_eq!(cp08(&c, "new.txt").unwrap(), vec!["shell_command_writes_path", "redirect"]);
    never_attributed(&c);
}

#[test]
fn removed_directory_covers_files_below_it() {
    let mut e = env();
    fs::remove_dir_all(e.top.join("sub")).unwrap();
    let c = bash(&mut e, "rm -rf sub", false, "");
    assert_eq!(cp08(&c, "sub/b.txt").unwrap(), vec!["shell_command_writes_path", "remove"]);
}

#[test]
fn reads_failures_unresolved_targets_and_directory_changes_do_not_count() {
    for (cmd, is_err, res) in [
        ("cat a.txt", false, ""),
        ("git diff a.txt", false, ""),
        ("echo x > a.txt", true, "The user doesn't want to proceed"),
        ("echo x > a.txt", true, "Exit code 1\nfailed"),
        ("echo x > $TARGET", false, ""),
        ("echo x > *.txt", false, ""),
        ("cd sub && echo x > a.txt", false, ""),
        ("echo 'a.txt' > other.txt", false, ""),
    ] {
        let mut e = env();
        fs::write(e.top.join("a.txt"), "one\nTWO\n").unwrap();
        let c = bash(&mut e, cmd, is_err, res);
        assert!(cp08(&c, "a.txt").is_none(), "{cmd}: {:?}", cp08(&c, "a.txt"));
        never_attributed(&c);
    }
}

#[test]
fn a_command_that_writes_another_file_gives_no_candidate_here() {
    let mut e = env();
    fs::write(e.top.join("a.txt"), "one\nTWO\n").unwrap();
    let c = bash(&mut e, "echo unrelated > other.txt", false, "");
    assert!(cp08(&c, "a.txt").is_none());
}

#[test]
fn literal_cd_is_followed_but_an_unknown_one_is_not_guessed() {
    let mut e = env();
    fs::write(e.top.join("sub/b.txt"), "y\n").unwrap();
    let c = bash(&mut e, "cd sub && sed -i '' 's/x/y/' b.txt", false, "");
    assert_eq!(cp08(&c, "sub/b.txt").unwrap(), vec!["shell_command_writes_path", "in_place_edit"]);

    let mut e = env();
    fs::write(e.top.join("sub/b.txt"), "y\n").unwrap();
    let c = bash(&mut e, "cd \"$PROJECT_DIR/sub\" && sed -i '' 's/x/y/' b.txt", false, "");
    assert!(cp08(&c, "sub/b.txt").is_none(), "unknown directory: no guess");
}
