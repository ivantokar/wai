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

struct Env {
    _repo: tempfile::TempDir,
    _files: tempfile::TempDir,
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

    Env { _repo: repo, _files: files, top, store, wt }
}

fn edit_calc(top: &Path) {
    let p = top.join("src/calc.py");
    let s = fs::read_to_string(&p).unwrap();
    fs::write(&p, s.replacen("def add(a, b):", "def add(a: int, b: int) -> int:", 1)).unwrap();
}

fn commit_at(top: &Path, date: &str, msg: &str) {
    let ok = Command::new("git").current_dir(top).env("GIT_COMMITTER_DATE", date).env("GIT_AUTHOR_DATE", date).args(["commit", "-qam", msg]).status().unwrap().success();
    assert!(ok);
}

#[test]
fn evidence_reported_after_the_commit_cannot_explain_it() {
    // the recorded session is from 2026-12-19; a commit made on 2026-12-01 predates it
    let e = setup();
    edit_calc(&e.top);
    commit_at(&e.top, "2026-12-01T00:00:00Z", "annotate add (earlier)");
    let sha = git::log(&e.top, 1).unwrap()[0].sha.clone();
    let c = inspect_commit(&e.store, &e.wt, &e.top, &sha).unwrap();
    let f = c.files.iter().find(|f| f.path == "src/calc.py").unwrap();
    assert!(f.hunks[0].claims.is_empty() && f.hunks[0].unknown, "later evidence must not attribute an earlier commit: {:?}", f.hunks[0].claims);
    assert!(f.file_claims.is_empty());
}

#[test]
fn evidence_before_the_commit_is_only_a_qualified_historical_candidate() {
    let e = setup();
    edit_calc(&e.top);
    commit_at(&e.top, "2026-12-25T00:00:00Z", "annotate add");
    let sha = git::log(&e.top, 1).unwrap()[0].sha.clone();
    let c = inspect_commit(&e.store, &e.wt, &e.top, &sha).unwrap();
    let claims = &c.files.iter().find(|f| f.path == "src/calc.py").unwrap().hunks[0].claims;
    assert!(claims.iter().all(|c| c.claim != "current_attribution"), "a commit never gets the working tree's claim");
    let h = claims.iter().find(|c| c.claim == "historical_candidate").expect("qualified candidate");
    assert_eq!((h.status, h.rule), ("inferred", "CP-03"));
    assert!(h.reasons.contains(&"evidence_not_later_than_commit") && h.reasons.contains(&"commit_time_alone_is_not_causal_proof"), "{:?}", h.reasons);
}

#[test]
fn a_committed_agent_edit_keeps_its_evidence_and_the_tabs_navigate_it() {
    let Env { _repo, _files, top, store, wt } = setup();
    // the agent's edit, then a commit that contains it
    edit_calc(&top);
    commit_at(&top, "2026-12-25T00:00:00Z", "annotate add");
    assert!(inspect(&store, &wt, &top).unwrap().files.is_empty(), "nothing left in the working tree");

    let log = git::log(&top, 10).unwrap();
    assert_eq!(log.iter().map(|c| c.subject.as_str()).collect::<Vec<_>>(), ["annotate add", "baseline"]);
    let c = inspect_commit(&store, &wt, &top, &log[0].sha).unwrap();
    let file = c.files.iter().find(|f| f.path == "src/calc.py").expect("committed file listed");
    assert_eq!(file.side, Side::Committed);
    let claims = &file.hunks[0].claims;
    assert!(claims.iter().any(|c| c.claim == "historical_candidate" && c.status == "inferred" && c.rule == "CP-03"), "{claims:?}");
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
    assert!(turns.iter().any(|t| t.title.contains("add type annotations") && t.lines.len() > 1), "{turns:?}");
    app.set_commits(commits, Box::new(move |sha| inspect_commit(&loader_store, &cwt, &ctop, sha).map_err(|e| e.to_string())));
    app.set_turns(turns);
    assert_eq!(app.tab(), Tab::Changes);
    app.handle(Key::Tab);
    assert_eq!(app.tab(), Tab::Commits);
    app.handle(Key::Enter);
    assert_eq!(app.cmp.files[0].side, Side::Committed, "commit changes are shown");
    // the graph describes the commit on screen, never the working tree
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let seen2 = seen.clone();
    app.set_grapher(Box::new(move |cmp, _root| {
        seen2.borrow_mut().push(cmp.id.clone());
        Err("probe".into())
    }));
    let commit_id = app.cmp.id.clone();
    app.handle(Key::Char('g'));
    assert_eq!(seen.borrow().as_slice(), std::slice::from_ref(&commit_id), "graph is built from the commit comparison");
    assert_eq!(app.cmp.files[0].side, Side::Committed);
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

#[test]
fn refresh_brings_in_new_evidence_without_disturbing_an_open_commit_or_search() {
    use wai::tui::Refreshed;
    let e = setup();
    edit_calc(&e.top);
    let before = inspect(&e.store, &e.wt, &e.top).unwrap();
    let mut app = App::new(before.clone());
    let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::<bool>::new()));
    let seen = calls.clone();
    let (top, wt) = (e.top.clone(), e.wt.clone());
    let store = e.store;
    let mut served = false;
    app.set_refresher(Box::new(move |force| {
        seen.borrow_mut().push(force);
        if !force && served {
            return Ok(None); // nothing new on the cheap periodic check
        }
        served = true;
        Ok(Some(Refreshed { cmp: inspect(&store, &wt, &top).unwrap(), commits: vec![], turns: vec![wai::render::Turn { title: "#1 prompt".into(), lines: vec!["prompt: x".into()], keys: vec![] }], status: "history on · live off · 7 events".into(), new_events: 3 }))
    }));
    app.tick();
    assert_eq!(calls.borrow().as_slice(), [false], "the periodic tick does the cheap check");
    app.tick();
    assert_eq!(calls.borrow().len(), 2);
    app.handle(Key::Char('r'));
    assert_eq!(calls.borrow().last(), Some(&true), "r forces a full refresh");
    // while a search is open the tick must not touch anything
    app.handle(Key::Search);
    let n = calls.borrow().len();
    app.tick();
    assert_eq!(calls.borrow().len(), n, "no refresh during search");
}

#[test]
fn s_jumps_from_a_change_to_the_session_that_holds_its_evidence() {
    let e = setup();
    edit_calc(&e.top);
    let mut app = App::new(inspect(&e.store, &e.wt, &e.top).unwrap());
    app.set_turns(render::turns(&e.store.events_detailed(&e.wt).unwrap()));
    app.handle(Key::Down); // first hunk of src/calc.py
    app.handle(Key::Char('s'));
    assert_eq!(app.tab(), Tab::Sessions, "jumped to the session view");
    // a change nothing explains stays put and says so
    let e2 = setup();
    fs::write(e2.top.join("src/util.py"), "x = 1\n").unwrap();
    let mut other = App::new(inspect(&e2.store, &e2.wt, &e2.top).unwrap());
    other.set_turns(vec![]);
    other.handle(Key::Down);
    other.handle(Key::Char('s'));
    assert_eq!(other.tab(), Tab::Changes, "no evidence, no jump");
}

#[test]
fn every_view_survives_tiny_and_narrow_terminals() {
    use ratatui::{backend::TestBackend, Terminal};
    let e = setup();
    edit_calc(&e.top);
    let mut app = App::new(inspect(&e.store, &e.wt, &e.top).unwrap());
    app.set_turns(render::turns(&e.store.events_detailed(&e.wt).unwrap()));
    app.set_commits(git::log(&e.top, 5).unwrap(), Box::new(|_| Err("n/a".into())));
    for (w, h) in [(1, 1), (10, 3), (40, 8), (79, 24), (99, 30), (100, 30), (200, 60)] {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        for keys in [&[][..], &[Key::Tab], &[Key::Tab], &[Key::Char('?')], &[Key::Char('?'), Key::Char('1'), Key::Down, Key::PageDown]] {
            for k in keys {
                app.handle(*k);
            }
            t.draw(|f| app.draw(f)).unwrap_or_else(|e| panic!("draw failed at {w}x{h}: {e}"));
        }
    }
}

#[test]
fn compact_event_loading_gives_the_same_comparison_as_full_payloads() {
    // a very long prompt must not change attribution: only its first line is ever used
    let mut e = setup();
    for (provider, name) in [("claude", "f01"), ("claude", "f02"), ("claude", "f03"), ("codex", "f01"), ("codex", "f02")] {
        let Ok(raw) = fs::read_to_string(format!("tests/fixtures/{provider}/{name}.jsonl")) else { continue };
        let f = e._files.path().join(format!("{provider}-{name}.jsonl"));
        fs::write(&f, raw.replace("__FX_CWD__", &e.top.to_string_lossy())).unwrap();
        let p = if provider == "codex" { Provider::Codex } else { Provider::Claude };
        import_file(&mut e.store, p, &f).unwrap();
    }
    edit_calc(&e.top);
    fs::write(e.top.join("src/util.py"), "def clamp(x, lo, hi):\n    return x\n").unwrap();
    fs::write(e.top.join("brand_new.py"), "x = 1\n").unwrap();
    let compact = e.store.events_compact(&e.wt, None, None).unwrap();
    let full = e.store.events_detailed(&e.wt).unwrap();
    let keys = |v: &[wai::storage::EventRow]| v.iter().map(|x| (x.key.clone(), x.kind.clone())).collect::<Vec<_>>();
    assert!(compact.len() <= full.len() && !compact.is_empty());
    assert!(keys(&compact).iter().all(|k| keys(&full).contains(k)), "compact is a subset of the full set, same order");
    let c = inspect(&e.store, &e.wt, &e.top).unwrap();
    assert!(c.files.iter().any(|f| f.path == "src/calc.py" && f.hunks.iter().any(|h| !h.claims.is_empty())), "attribution survives compact loading");
}

#[test]
fn only_events_after_the_files_baseline_commit_are_loaded_but_prompts_are_kept() {
    let mut e = setup();
    let raw = fs::read_to_string("tests/fixtures/claude/f01.jsonl").unwrap().replace("__FX_CWD__", &e.top.to_string_lossy());
    let f = e._files.path().join("s.jsonl");
    fs::write(&f, raw).unwrap();
    import_file(&mut e.store, Provider::Claude, &f).unwrap();
    let all = e.store.events_compact(&e.wt, None, None).unwrap();
    // a window that starts after the whole fixture (2026-12-19) drops its edits but not the prompt of a session
    // that still has an event inside the window
    let t_20 = 1797724800; // 2026-12-20T00:00:00Z
    assert!(e.store.events_compact(&e.wt, Some(t_20), None).unwrap().is_empty(), "nothing in the window, so no session is involved");
    let t_mid = 1797706483; // a few seconds after the first prompt of f01
    let mid = e.store.events_compact(&e.wt, Some(t_mid), None).unwrap();
    assert!(mid.iter().any(|x| x.kind == "message.user"), "the prompt, written before the window starts, is kept for its session");
    let early = e.store.events_compact(&e.wt, None, Some(1797706482)).unwrap();
    assert!(!early.is_empty() && early.len() < all.len(), "an upper bound limits the load: {} of {}", early.len(), all.len());
    // an uncommitted change is only compared with evidence after its baseline: a baseline newer than
    // the recorded session (commit on 2026-12-25) leaves no candidate
    g(&e.top, &["add", "-A"]);
    edit_calc(&e.top);
    commit_at(&e.top, "2026-12-25T00:00:00Z", "baseline after the session");
    edit_calc_again(&e.top);
    let c = inspect(&e.store, &e.wt, &e.top).unwrap();
    assert!(c.files[0].hunks.iter().all(|h| h.claims.is_empty()), "evidence older than the baseline must not explain the change");
}

fn edit_calc_again(top: &Path) {
    let p = top.join("src/calc.py");
    let s = fs::read_to_string(&p).unwrap();
    fs::write(&p, s.replacen("def sub(a, b):", "def sub(a: int, b: int) -> int:", 1)).unwrap();
}

#[test]
fn the_terminal_view_keeps_only_the_most_recent_sessions_but_the_listing_shows_all() {
    let mut e = setup();
    for (n, sid) in ["s-old", "s-mid", "s-new"].iter().enumerate() {
        let cwd = e.top.to_string_lossy().to_string();
        let at = format!("2026-12-{:02}T10:00:00Z", 10 + n);
        let l = serde_json::json!({"type":"user","cwd":cwd,"sessionId":sid,"uuid":format!("u{n}"),"timestamp":at,"message":{"role":"user","content":format!("prompt {sid}")}});
        let f = e._files.path().join(format!("{sid}.jsonl"));
        fs::write(&f, format!("{l}\n")).unwrap();
        import_file(&mut e.store, Provider::Claude, &f).unwrap();
    }
    let all = e.store.events_for_sessions(&e.wt, None).unwrap();
    let recent = e.store.events_for_sessions(&e.wt, Some(3)).unwrap();
    let streams = |v: &Vec<wai::storage::EventRow>| v.iter().map(|x| x.stream_id.clone()).collect::<std::collections::BTreeSet<_>>().len();
    assert_eq!(streams(&all), 4, "the fixture session plus three");
    assert_eq!(streams(&recent), 3);
    let text = format!("{:?}", recent.iter().map(|x| x.payload.clone()).collect::<Vec<_>>());
    assert!(text.contains("prompt s-new") && text.contains("prompt s-mid") && !text.contains("prompt s-old"), "the newest sessions are kept");
}
