//! Commit history view: a committed agent edit keeps its evidence; the TUI tabs behave.
use std::fs;
use std::path::Path;
use std::process::Command;
use wai::git;
use wai::ingest::{import_file, Provider};
use wai::provenance::{inspect, inspect_commit, Side};
use wai::render;
use wai::storage::Store;
use wai::tui::{App, Key, Tab};

fn g(top: &Path, args: &[&str]) {
    assert!(Command::new("git").current_dir(top).args(args).status().unwrap().success(), "{args:?}");
}

#[test]
fn a_committed_agent_edit_keeps_its_evidence_and_the_tabs_navigate_it() {
    let repo = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(repo.path()).unwrap();
    g(&top, &["init", "-q", "-b", "main"]);
    g(&top, &["config", "user.email", "t@example.invalid"]);
    g(&top, &["config", "user.name", "T"]);
    fs::create_dir_all(top.join("src")).unwrap();
    let calc = "def add(a, b):\n    return a + b\n\n\ndef sub(a, b):\n    return a - b\n\n\ndef mul(a, b):\n    return a * b\n";
    fs::write(top.join("src/calc.py"), calc).unwrap();
    fs::write(top.join("src/util.py"), "def clamp(x, lo, hi):\n    return max(lo, min(x, hi))\n").unwrap();
    fs::write(top.join("src/old.txt"), "obsolete\n").unwrap();
    fs::write(top.join("src/dup.py"), "x = 1\nprint(x)\n\nx = 1\nprint(x)\n").unwrap();
    g(&top, &["add", "-A"]);
    g(&top, &["commit", "-qm", "baseline"]);
    let mut store = Store::open_in_memory().unwrap();
    let wt = store.register(&git::locate(&top).unwrap(), true).unwrap().worktree_id;
    let files = tempfile::tempdir().unwrap();
    let raw = fs::read_to_string("tests/fixtures/claude/f01.jsonl").unwrap().replace("__FX_CWD__", &top.to_string_lossy());
    let f = files.path().join("s.jsonl");
    fs::write(&f, raw).unwrap();
    import_file(&mut store, Provider::Claude, &f).unwrap();

    // the agent's edit, then a commit that contains it
    let p = top.join("src/calc.py");
    let s = fs::read_to_string(&p).unwrap();
    fs::write(&p, s.replacen("def add(a, b):", "def add(a: int, b: int) -> int:", 1)).unwrap();
    g(&top, &["commit", "-qam", "annotate add"]);
    assert!(inspect(&store, &wt, &top).unwrap().files.is_empty(), "nothing left in the working tree");

    let log = git::log(&top, 10).unwrap();
    assert_eq!(log.iter().map(|c| c.subject.as_str()).collect::<Vec<_>>(), ["annotate add", "baseline"]);
    let c = inspect_commit(&store, &wt, &top, &log[0].sha).unwrap();
    let file = c.files.iter().find(|f| f.path == "src/calc.py").expect("committed file listed");
    assert_eq!(file.side, Side::Committed);
    let claims = &file.hunks[0].claims;
    assert!(claims.iter().any(|c| c.claim == "current_attribution" && c.status == "inferred" && c.rule == "CP-03"), "{claims:?}");
    // the root commit has a diff too, with nothing explaining it
    let root = inspect_commit(&store, &wt, &top, &log[1].sha).unwrap();
    assert!(!root.files.is_empty() && root.files.iter().all(|f| f.hunks.iter().all(|h| h.unknown)));
    // only a hex object id is accepted
    assert!(inspect_commit(&store, &wt, &top, "--output=/tmp/x").is_err());
    assert!(inspect_commit(&store, &wt, &top, "HEAD").is_err());

    // the TUI: Commits tab lists them, Enter opens one, Esc returns, Sessions lists the prompt
    let mut app = App::new(inspect(&store, &wt, &top).unwrap());
    let (cwt, ctop) = (wt.clone(), top.clone());
    let loader_store = store;
    let commits = log.clone();
    let turns = render::turns(&loader_store.events_detailed(&wt).unwrap());
    assert!(turns.iter().any(|(t, l)| t.contains("add type annotations") && l.len() > 1), "{turns:?}");
    app.set_commits(commits, Box::new(move |sha| inspect_commit(&loader_store, &cwt, &ctop, sha).map_err(|e| e.to_string())));
    app.set_turns(turns);
    assert_eq!(app.tab(), Tab::Changes);
    app.handle(Key::Tab);
    assert_eq!(app.tab(), Tab::Commits);
    app.handle(Key::Enter);
    assert_eq!(app.cmp.files[0].side, Side::Committed, "commit changes are shown");
    app.handle(Key::Char('g'));
    assert_eq!(app.cmp.files[0].side, Side::Committed, "graph is refused while viewing a commit");
    assert!(!app.handle(Key::Esc), "Esc leaves the commit, it does not quit");
    assert!(app.cmp.files.is_empty(), "working tree view restored");
    app.handle(Key::Char('3'));
    assert_eq!(app.tab(), Tab::Sessions);
    app.handle(Key::BackTab);
    assert_eq!(app.tab(), Tab::Commits);
    assert!(!app.handle(Key::Esc), "Esc returns to the Changes tab");
    assert_eq!(app.tab(), Tab::Changes);
    assert!(app.handle(Key::Char('q')));
}
