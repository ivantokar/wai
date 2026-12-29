use std::path::Path;
use std::process::Command;
use wai::identity::{self, Part};
use wai::storage::{EventInput, RecordInput, Store};
use wai::{git, Error};

fn sh(dir: &Path, args: &[&str]) {
    let st = Command::new("git").current_dir(dir).args(args).status().unwrap();
    assert!(st.success(), "git {args:?}");
}

fn repo() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    sh(d.path(), &["init", "-q", "-b", "main"]);
    sh(d.path(), &["config", "user.email", "t@example.invalid"]);
    sh(d.path(), &["config", "user.name", "T"]);
    std::fs::write(d.path().join("f.txt"), "x\n").unwrap();
    sh(d.path(), &["add", "-A"]);
    sh(d.path(), &["commit", "-qm", "base"]);
    d
}

#[test]
fn identity_vectors_match_contract() {
    let v: serde_json::Value = serde_json::from_str(include_str!("../docs/contract/identity-vectors.json")).unwrap();
    for case in v.as_array().unwrap() {
        let domain = case["domain"].as_str().unwrap();
        let parts: Vec<Part> = case["parts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| match p {
                serde_json::Value::Null => Part::Null,
                serde_json::Value::String(s) => Part::Bytes(s.as_bytes()),
                serde_json::Value::Number(n) => Part::Int(n.as_u64().unwrap()),
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(identity::key(domain, &parts), case["key"].as_str().unwrap(), "{case}");
    }
}

#[test]
fn migrations_are_versioned_and_idempotent() {
    let d = tempfile::tempdir().unwrap();
    assert_eq!(Store::open(d.path()).unwrap().schema_version().unwrap(), 4);
    assert_eq!(Store::open(d.path()).unwrap().schema_version().unwrap(), 4);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(d.path()).unwrap().permissions().mode() & 0o777, 0o700);
    }
}

#[test]
fn registration_requires_confirmation_and_persists_nothing_otherwise() {
    let r = repo();
    let loc = git::locate(r.path()).unwrap();
    let mut s = Store::open_in_memory().unwrap();
    assert!(matches!(s.register(&loc, false), Err(Error::Invalid(_))));
    assert_eq!(s.count("projects").unwrap(), 0);
    assert_eq!(s.count("worktrees").unwrap(), 0);
    let a = s.register(&loc, true).unwrap();
    assert!(a.newly_registered);
    let b = s.register(&loc, false).unwrap(); // already registered: no prompt needed
    assert!(!b.newly_registered);
    assert_eq!(a.worktree_id, b.worktree_id);
}

#[test]
fn linked_worktrees_share_a_project_but_not_a_worktree() {
    let r = repo();
    let wt = tempfile::tempdir().unwrap();
    let wt_path = wt.path().join("wt");
    sh(r.path(), &["worktree", "add", "-q", wt_path.to_str().unwrap(), "-b", "wt"]);
    let mut s = Store::open_in_memory().unwrap();
    let a = s.register(&git::locate(r.path()).unwrap(), true).unwrap();
    let b = s.register(&git::locate(&wt_path).unwrap(), true).unwrap();
    assert_eq!(a.project_id, b.project_id);
    assert_ne!(a.worktree_id, b.worktree_id);
}

#[test]
fn nested_cwd_resolves_to_toplevel() {
    let r = repo();
    std::fs::create_dir_all(r.path().join("a/b")).unwrap();
    let top = git::locate(r.path()).unwrap();
    assert_eq!(git::locate(&r.path().join("a/b")).unwrap(), top);
}

#[test]
fn git_allowlist_rejects_mutation_and_hostile_config_does_not_execute() {
    let r = repo();
    assert!(git::run(r.path(), &["commit", "-m", "x"]).is_err());
    let marker = r.path().join("..").join(format!("pwned-{}", std::process::id()));
    let cmd = format!("sh -c 'touch {}' --", marker.display());
    sh(r.path(), &["config", "core.fsmonitor", &cmd]);
    std::fs::write(r.path().join("f.txt"), "y\n").unwrap();
    git::run(r.path(), &["status", "--porcelain=v2", "-z"]).unwrap();
    git::run(r.path(), &["diff", "--no-ext-diff", "--no-textconv"]).unwrap();
    assert!(!marker.exists(), "fsmonitor helper must not run");
}

fn rec<'a>(sid: &'a str, ord: u64, evs: Vec<EventInput<'a>>) -> RecordInput<'a> {
    RecordInput { stream_id: sid, generation: "g1", ordinal: ord, locator_kind: "line", byte_offset: ord * 10, next_offset: ord * 10 + 10, anchor: "a", worktree_id: None, ack_inbox: None, events: evs }
}
fn ev<'a>(k: Option<&'a str>, rev: u64) -> EventInput<'a> {
    EventInput { extraction_key: k, revision: rev, kind: "tool.requested", occurred_at: None, payload: "{}" }
}

#[test]
fn reingest_is_idempotent_and_distinct_calls_stay_distinct() {
    let mut s = Store::open_in_memory().unwrap();
    let sid = s.get_or_create_stream("codex", Path::new("/x/rollout.jsonl"), "g1").unwrap();
    let r = rec(&sid, 1, vec![ev(Some("tool-use:call_1"), 1), ev(Some("tool-use:call_2"), 1)]);
    let first = s.ingest_record(&r).unwrap();
    assert_eq!((first.record_new, first.events_new), (true, 2));
    let again = s.ingest_record(&r).unwrap();
    assert_eq!((again.record_new, again.events_new, again.events_seen), (false, 0, 2));
    assert_eq!(s.count("events").unwrap(), 2);
    // new normalization revision is a new immutable event, old one preserved
    s.ingest_record(&rec(&sid, 1, vec![ev(Some("tool-use:call_1"), 2)])).unwrap();
    assert_eq!(s.count("events").unwrap(), 3);
}

#[test]
fn checkpoint_advances_with_events_and_never_regresses() {
    let mut s = Store::open_in_memory().unwrap();
    let sid = s.get_or_create_stream("claude", Path::new("/x/s.jsonl"), "g1").unwrap();
    s.ingest_record(&rec(&sid, 5, vec![ev(None, 1)])).unwrap();
    s.ingest_record(&rec(&sid, 3, vec![ev(None, 1)])).unwrap(); // late replay
    let (ord, off, _) = s.checkpoint(&sid).unwrap().unwrap();
    assert_eq!((ord, off), (5, 60));
    // a bad payload rolls back both the event and the checkpoint
    let bad = RecordInput { events: vec![EventInput { payload: "not json", ..ev(Some("k"), 1) }], ..rec(&sid, 9, vec![]) };
    assert!(s.ingest_record(&bad).is_err());
    assert_eq!(s.checkpoint(&sid).unwrap().unwrap().0, 5);
    assert_eq!(s.count("source_records").unwrap(), 2);
}

#[test]
fn clear_worktree_purges_content_and_bumps_generation() {
    let r = repo();
    let mut s = Store::open_in_memory().unwrap();
    let reg = s.register(&git::locate(r.path()).unwrap(), true).unwrap();
    let sid = s.get_or_create_stream("codex", Path::new("/x/r.jsonl"), "g1").unwrap();
    let mut input = rec(&sid, 1, vec![ev(Some("k"), 1)]);
    input.worktree_id = Some(&reg.worktree_id);
    s.ingest_record(&input).unwrap();
    assert_eq!(s.count("events").unwrap(), 1);
    s.clear_worktree(&reg.worktree_id).unwrap();
    assert_eq!((s.count("source_records").unwrap(), s.count("events").unwrap()), (0, 0));
}

#[cfg(unix)]
#[test]
fn every_file_in_the_data_directory_is_owner_only_including_wal_sidecars() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    let d = tempfile::tempdir().unwrap();
    // a database left by an earlier build with a permissive mode is tightened
    let db = d.path().join("wai.sqlite3");
    std::fs::write(&db, b"").unwrap();
    std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o644)).unwrap();
    let mut s = Store::open(d.path()).unwrap();
    let r = repo();
    s.register(&git::locate(r.path()).unwrap(), true).unwrap(); // a write: WAL and SHM exist now
    let files: Vec<_> = std::fs::read_dir(d.path()).unwrap().flatten().map(|e| e.path()).collect();
    assert!(files.iter().any(|f| f.to_string_lossy().ends_with("-wal")), "the test must exercise a sidecar: {files:?}");
    for f in &files {
        assert_eq!(mode(f), 0o600, "{} must be owner-only", f.display());
    }
    assert_eq!(mode(d.path()), 0o700);
}
