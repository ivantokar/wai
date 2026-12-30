//! Provider edge cases: Claude subagent sidechains and a Codex fork that replays its parent's history.
use std::fs;
use std::path::Path;
use std::process::Command;
use wai::git;
use wai::ingest::{import_file, Provider};
use wai::provenance::inspect;
use wai::storage::Store;

fn g(top: &Path, args: &[&str]) {
    assert!(Command::new("git").current_dir(top).args(args).status().unwrap().success(), "{args:?}");
}

struct Env {
    _repo: tempfile::TempDir,
    files: tempfile::TempDir,
    top: std::path::PathBuf,
    store: Store,
    wt: String,
}

fn setup() -> Env {
    let repo = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(repo.path()).unwrap();
    g(&top, &["init", "-q", "-b", "main"]);
    g(&top, &["config", "user.email", "t@example.invalid"]);
    g(&top, &["config", "user.name", "T"]);
    fs::create_dir_all(top.join("src")).unwrap();
    fs::write(top.join("src/calc.py"), "def add(a, b):\n    return a + b\n").unwrap();
    g(&top, &["add", "-A"]);
    g(&top, &["commit", "-qm", "base"]);
    let mut store = Store::open_in_memory().unwrap();
    let wt = store.register(&git::locate(&top).unwrap(), true).unwrap().worktree_id;
    Env { _repo: repo, files: tempfile::tempdir().unwrap(), top, store, wt }
}

fn edit(e: &Env) {
    let p = e.top.join("src/calc.py");
    let s = fs::read_to_string(&p).unwrap();
    fs::write(&p, s.replacen("def add(a, b):", "def add(a: int, b: int) -> int:", 1)).unwrap();
}

#[test]
fn a_claude_subagent_edit_is_flagged_as_sidechain_and_still_attributed_as_inferred_only() {
    let mut e = setup();
    let raw = fs::read_to_string("tests/fixtures/claude/f01.jsonl").unwrap().replace("__FX_CWD__", &e.top.to_string_lossy()).replace("\"isSidechain\": false", "\"isSidechain\": true");
    let f = e.files.path().join("side.jsonl");
    fs::write(&f, raw).unwrap();
    import_file(&mut e.store, Provider::Claude, &f).unwrap();
    assert!(e.store.events_detailed(&e.wt).unwrap().iter().any(|x| x.payload["sidechain"] == true), "events carry the sidechain flag");
    edit(&e);
    let c = inspect(&e.store, &e.wt, &e.top).unwrap();
    let claims = &c.files[0].hunks[0].claims;
    assert!(claims.iter().any(|c| c.claim == "current_attribution" && c.status == "inferred"), "{claims:?}");
    assert!(claims.iter().all(|c| !(c.claim == "current_attribution" && c.status == "observed")));
}

#[test]
fn a_codex_fork_that_replays_its_parent_never_upgrades_the_claim_and_keeps_every_source() {
    let mut e = setup();
    let raw = fs::read_to_string("tests/fixtures/codex/f01.jsonl").unwrap().replace("__FX_CWD__", &e.top.to_string_lossy());
    // the fork is a second rollout file with a different session id that repeats the parent's items
    let forked = raw.replace("01a28fa2-38ef-73d1-b9b6-a6e756d5c714", "01a28fa2-ffff-73d1-b9b6-a6e756d5c999");
    assert_ne!(forked, raw, "fixture session id was replaced");
    for (name, body) in [("parent.jsonl", &raw), ("fork.jsonl", &forked)] {
        let f = e.files.path().join(name);
        fs::write(&f, body).unwrap();
        import_file(&mut e.store, Provider::Codex, &f).unwrap();
    }
    edit(&e);
    let c = inspect(&e.store, &e.wt, &e.top).unwrap();
    let claims = &c.files[0].hunks[0].claims;
    let a = claims.iter().find(|c| c.claim == "current_attribution").expect("still attributed");
    assert_eq!((a.status, a.rule), ("inferred", "CP-03"));
    assert!(a.reasons.contains(&"same_call_replayed_in_another_session"), "a replayed call must be named as such: {:?}", a.reasons);
    assert!(!a.reasons.contains(&"corroborated_by_multiple_observations"), "a fork is not independent corroboration: {:?}", a.reasons);
    assert!(a.evidence.len() >= 2, "both sessions stay visible as sources");
}
