//! Release-gate tests that close evidence gaps for AC-15, AC-17, AC-18, AC-20, AC-21.
use ratatui::backend::TestBackend;
use ratatui::Terminal;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use wai::ingest::{import_file, Provider, MAX_LINE};
use wai::provenance::{inspect, Side};
use wai::storage::Store;
use wai::{git, Error};

fn repo() -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let p = fs::canonicalize(d.path()).unwrap();
    for a in [&["init", "-q", "-b", "main"][..], &["config", "user.email", "t@example.invalid"], &["config", "user.name", "T"]] {
        assert!(Command::new("git").current_dir(&p).args(a).status().unwrap().success());
    }
    fs::write(p.join("f"), "x\n").unwrap();
    for a in [&["add", "-A"][..], &["commit", "-qm", "b"]] {
        assert!(Command::new("git").current_dir(&p).args(a).status().unwrap().success());
    }
    (d, p)
}

#[test]
fn ac15_oversize_record_is_a_diagnostic_and_following_records_still_import() {
    let (_g, top) = repo();
    let mut s = Store::open_in_memory().unwrap();
    s.register(&git::locate(&top).unwrap(), true).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("big.jsonl");
    let big = format!("{{\"type\":\"user\",\"cwd\":{:?},\"message\":{{\"content\":\"{}\"}}}}\n", top, "a".repeat(MAX_LINE + 10));
    let ok = format!("{{\"type\":\"user\",\"cwd\":{:?},\"uuid\":\"u\",\"message\":{{\"role\":\"user\",\"content\":\"hello\"}}}}\n", top);
    fs::write(&f, format!("{big}{ok}")).unwrap();
    let r = import_file(&mut s, Provider::Claude, &f).unwrap();
    assert!(r.diagnostics.iter().any(|d| d.kind == "oversized_record"));
    assert_eq!(r.records_seen, 2);
    assert!(s.event_rows(None).unwrap().iter().any(|e| e.2.contains("hello")));
    assert!(!s.event_rows(None).unwrap().iter().any(|e| e.2.len() > 1_000_000), "oversize content is never stored");
}

#[test]
fn ac17_hostile_filenames_are_represented_safely() {
    let (_g, top) = repo();
    let names = ["sp ace.txt", "quo\"te.txt", "new\nline.txt", "tab\there.txt", "ünï.txt"];
    for n in names {
        fs::write(top.join(n), "data\n").unwrap();
    }
    fs::write(top.join("f"), "changed\n").unwrap();
    let mut s = Store::open_in_memory().unwrap();
    let wt = s.register(&git::locate(&top).unwrap(), true).unwrap().worktree_id;
    let c = inspect(&s, &wt, &top).unwrap();
    for n in names {
        assert!(c.files.iter().any(|f| f.path == n && f.side == Side::Untracked), "{n:?} missing: {:?}", c.files.iter().map(|f| &f.path).collect::<Vec<_>>());
    }
    // rendering never passes raw control characters through
    let text = wai::render::changes(&c);
    assert!(!text.contains("new\nline.txt"));
    assert!(text.chars().all(|ch| !ch.is_control() || ch == '\n' || ch == '\t'));
}

#[test]
fn ac17_tracked_file_with_quoted_name_is_flagged_unsupported_not_misparsed() {
    let (_g, top) = repo();
    fs::write(top.join("q\"uote.txt"), "a\n").unwrap();
    assert!(Command::new("git").current_dir(&top).args(["add", "-A"]).status().unwrap().success());
    assert!(Command::new("git").current_dir(&top).args(["commit", "-qm", "q"]).status().unwrap().success());
    fs::write(top.join("q\"uote.txt"), "b\n").unwrap();
    let mut s = Store::open_in_memory().unwrap();
    let wt = s.register(&git::locate(&top).unwrap(), true).unwrap().worktree_id;
    let c = inspect(&s, &wt, &top).unwrap();
    let f = c.files.iter().find(|f| f.side == Side::Unstaged).expect("change still listed");
    assert_eq!(f.unsupported, Some("quoted_path"));
    assert!(f.hunks.is_empty());
}

#[test]
fn ac18_tui_survives_a_tiny_terminal_and_many_changes() {
    use wai::provenance::{Block, Comparison, FileReport, HunkReport};
    use wai::tui::{App, Key};
    let hunks: Vec<HunkReport> = (0..500).map(|i| HunkReport { block: Block { old_pos: i, removed: vec![], added: vec!["x".into()] }, claims: vec![], unknown: true }).collect();
    let cmp = Comparison { id: "0".repeat(64), attempts: vec![], files: vec![FileReport { path: "a".into(), side: Side::Unstaged, hunks, unsupported: None, file_claims: vec![] }] };
    let mut app = App::new(cmp);
    for (w, h) in [(1u16, 1u16), (10, 3), (20, 5), (200, 60)] {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        for _ in 0..3 {
            app.handle(Key::Down);
            t.draw(|f| app.draw(f)).unwrap();
        }
    }
}

#[test]
fn ac20_json_output_contains_no_raw_terminal_controls() {
    use wai::provenance::{Claim, Comparison, FileReport, HunkReport};
    let claim = Claim { claim: "current_attribution", status: "inferred", rule: "CP-03", reasons: vec![], evidence: vec![], prompt: Some("do it\u{1b}[2J\u{7}".into()) };
    let cmp = Comparison {
        id: "0".repeat(64),
        attempts: vec![],
        files: vec![FileReport { path: "p\u{1b}x".into(), side: Side::Staged, hunks: vec![HunkReport { block: wai::provenance::Block { old_pos: 1, removed: vec![], added: vec![] }, claims: vec![claim], unknown: false }], unsupported: None, file_claims: vec![] }],
    };
    let json = serde_json::to_string_pretty(&cmp).unwrap();
    assert!(json.chars().all(|c| !c.is_control() || c == '\n'), "raw control character in JSON");
    assert!(json.contains("\\u001b"));
    let plain = wai::render::changes(&cmp);
    assert!(plain.chars().all(|c| !c.is_control() || c == '\n' || c == '\t'));
}

#[test]
fn ac21_database_from_a_newer_build_is_refused_not_reset() {
    let dir = tempfile::tempdir().unwrap();
    {
        let _ = Store::open(dir.path()).unwrap();
    }
    let db = dir.path().join("wai.sqlite3");
    let st = Command::new("sqlite3").arg(&db).arg("INSERT INTO schema_migrations(version) VALUES (999);").status();
    if st.map(|s| s.success()).unwrap_or(false) {
        match Store::open(dir.path()) {
            Err(Error::Invalid(m)) => assert!(m.contains("newer")),
            other => panic!("must refuse: {:?}", other.map(|_| ())),
        }
        // refused without modifying: the marker row is still there
        let out = Command::new("sqlite3").arg(&db).arg("select count(*) from schema_migrations where version=999").output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "1");
    }
}

#[test]
fn ac09_core_has_no_network_or_model_dependency() {
    let manifest = fs::read_to_string("Cargo.toml").unwrap();
    for banned in ["reqwest", "hyper", "ureq", "openai", "anthropic", "tokio", "curl", "isahc", "surf"] {
        assert!(!manifest.contains(banned), "{banned} must not be a dependency of the P0 core");
    }
}

#[test]
fn ac15_rotation_to_a_larger_different_file_starts_a_new_generation() {
    let (_g, top) = repo();
    let mut s = Store::open_in_memory().unwrap();
    s.register(&git::locate(&top).unwrap(), true).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("rot.jsonl");
    let rec = |id: &str, text: &str| format!("{{\"type\":\"user\",\"cwd\":{:?},\"uuid\":\"{id}\",\"sessionId\":\"s\",\"message\":{{\"role\":\"user\",\"content\":\"{text}\"}}}}\n", top);
    fs::write(&f, format!("{}{}", rec("a1", "first file one"), rec("a2", "first file two"))).unwrap();
    import_file(&mut s, Provider::Claude, &f).unwrap();
    // rotated: same path, entirely different and LARGER content (so size alone cannot reveal it)
    fs::write(&f, format!("{}{}{}", rec("b1", "second file one"), rec("b2", "second file two"), rec("b3", "second file three"))).unwrap();
    let r = import_file(&mut s, Provider::Claude, &f).unwrap();
    assert!(r.generation_reset, "anchor mismatch must be detected");
    assert_eq!(r.records_seen, 3, "the new generation is read from the start");
    let all: String = s.event_rows(None).unwrap().into_iter().map(|r| r.2).collect();
    assert!(all.contains("first file one") && all.contains("second file three"), "earlier observations are preserved, not overwritten");
}
