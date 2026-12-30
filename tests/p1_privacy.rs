//! Deletion semantics: what `clear` and `remove` leave behind in the SQLite files (main file, WAL, FTS).
//! The claim tested is deliberately narrow: deleted evidence text is not recoverable from the Wai data
//! files of this process. It says nothing about backups, filesystem snapshots, swap, or the agents' own
//! history files, which Wai never modifies.
use std::fs;
use std::path::Path;
use std::process::Command;
use wai::git;
use wai::ingest::{import_file, Provider};
use wai::search::Query;
use wai::storage::Store;

const CANARY: &str = "zyxcanaryprompt9917";

fn g(top: &Path, args: &[&str]) {
    assert!(Command::new("git").current_dir(top).args(args).status().unwrap().success(), "{args:?}");
}

fn data_files_contain(dir: &Path, needle: &str) -> Vec<String> {
    fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_file())
        .filter(|e| fs::read(e.path()).map(|b| b.windows(needle.len()).any(|w| w == needle.as_bytes())).unwrap_or(false))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect()
}

fn setup(data: &Path) -> (tempfile::TempDir, std::path::PathBuf, String, Store) {
    let repo = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(repo.path()).unwrap();
    g(&top, &["init", "-q", "-b", "main"]);
    g(&top, &["config", "user.email", "t@example.invalid"]);
    g(&top, &["config", "user.name", "T"]);
    fs::write(top.join("a.py"), "x = 1\n").unwrap();
    g(&top, &["add", "-A"]);
    g(&top, &["commit", "-qm", "b"]);
    let mut store = Store::open(data).unwrap();
    let wt = store.register(&git::locate(&top).unwrap(), true).unwrap().worktree_id;
    let raw = fs::read_to_string("tests/fixtures/claude/f01.jsonl").unwrap().replace("__FX_CWD__", &top.to_string_lossy());
    let raw = raw.replacen("add type annotations", &format!("add type annotations {CANARY}"), 1);
    assert!(raw.contains(CANARY));
    let f = repo.path().join("session.jsonl");
    fs::write(&f, raw).unwrap();
    import_file(&mut store, Provider::Claude, &f).unwrap();
    let ids = vec![wt.clone()];
    store.index_pending(&ids).unwrap();
    assert!(!store.search(&ids, &Query { text: CANARY.into(), limit: 5, ..Default::default() }).unwrap().hits.is_empty(), "canary is searchable before deletion");
    (repo, top, wt, store)
}

#[test]
fn clear_leaves_no_recoverable_evidence_text_in_the_data_files() {
    let data = tempfile::tempdir().unwrap();
    let (_repo, _top, wt, mut store) = setup(data.path());
    assert!(!data_files_contain(data.path(), CANARY).is_empty(), "sanity: the canary is stored before clearing");
    store.clear_worktree(&wt).unwrap();
    drop(store);
    let leaks = data_files_contain(data.path(), CANARY);
    assert!(leaks.is_empty(), "deleted evidence still readable in: {leaks:?}");
}

#[test]
fn remove_leaves_no_recoverable_evidence_text_in_the_data_files() {
    let data = tempfile::tempdir().unwrap();
    let (_repo, _top, wt, mut store) = setup(data.path());
    store.remove_worktree(&wt).unwrap();
    drop(store);
    let leaks = data_files_contain(data.path(), CANARY);
    assert!(leaks.is_empty(), "removed evidence still readable in: {leaks:?}");
}
