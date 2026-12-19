use std::fs;
use std::path::PathBuf;
use std::process::Command;
use wai::git;
use wai::ingest::{import_file, Provider};
use wai::storage::Store;

fn repo() -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let p = fs::canonicalize(d.path()).unwrap();
    for a in [&["init", "-q", "-b", "main"][..], &["config", "user.email", "t@example.invalid"], &["config", "user.name", "T"]] {
        assert!(Command::new("git").current_dir(&p).args(a).status().unwrap().success());
    }
    fs::write(p.join("f"), "x").unwrap();
    for a in [&["add", "-A"][..], &["commit", "-qm", "b"]] {
        assert!(Command::new("git").current_dir(&p).args(a).status().unwrap().success());
    }
    (d, p)
}
fn fx(provider: &str, name: &str, cwd: &std::path::Path, to: &std::path::Path) {
    let raw = fs::read_to_string(format!("tests/fixtures/{provider}/{name}.jsonl")).unwrap();
    fs::write(to, raw.replace("__FX_CWD__", &cwd.to_string_lossy())).unwrap();
}

#[test]
fn resumed_codex_session_appends_turns_to_the_same_stream() {
    let (_g, top) = repo();
    let dir = tempfile::tempdir().unwrap();
    let mut s = Store::open_in_memory().unwrap();
    s.register(&git::locate(&top).unwrap(), true).unwrap();
    let f = dir.path().join("r.jsonl");
    // first run: the original session as it was before `resume` (leading records of the final file)
    let full = dir.path().join("full.jsonl");
    fx("codex", "f05", &top, &full); // f05 is the resumed session: two turns in one rollout file
    let lines: Vec<String> = fs::read_to_string(&full).unwrap().lines().map(str::to_owned).collect();
    let turn_starts: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.contains("\"task_started\"")).map(|(i, _)| i).collect();
    assert_eq!(turn_starts.len(), 2, "fixture must contain the resumed second turn");
    fs::write(&f, lines[..turn_starts[1]].join("\n") + "\n").unwrap();
    import_file(&mut s, Provider::Codex, &f).unwrap();
    let before = s.count("events").unwrap();
    fs::write(&f, lines.join("\n") + "\n").unwrap();
    let r = import_file(&mut s, Provider::Codex, &f).unwrap();
    assert!(!r.generation_reset, "append is not a new generation");
    assert_eq!(s.count("source_streams").unwrap(), 1);
    assert!(s.count("events").unwrap() > before);
    let prompts = s.event_rows(None).unwrap().into_iter().filter(|r| r.0 == "message.user").count();
    assert_eq!(prompts, 2, "both turns' prompts are present exactly once");
}

#[test]
fn concurrent_sessions_keep_their_own_prompts() {
    let (_g, top) = repo();
    let dir = tempfile::tempdir().unwrap();
    let mut s = Store::open_in_memory().unwrap();
    let reg = s.register(&git::locate(&top).unwrap(), true).unwrap();
    for (prov, name, p) in [("codex", "f01", Provider::Codex), ("codex", "f05", Provider::Codex), ("claude", "f01", Provider::Claude)] {
        let f = dir.path().join(format!("{prov}-{name}.jsonl"));
        fx(prov, name, &top, &f);
        import_file(&mut s, p, &f).unwrap();
    }
    assert_eq!(s.count("source_streams").unwrap(), 3);
    let rows = s.events_detailed(&reg.worktree_id).unwrap();
    let mut by_stream: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for e in rows.iter().filter(|e| e.kind == "message.user") {
        by_stream.entry(e.stream_id.clone()).or_default().push(e.payload["text"].as_str().unwrap().to_string());
    }
    assert_eq!(by_stream.len(), 3);
    let mut sizes: Vec<usize> = by_stream.values().map(Vec::len).collect();
    sizes.sort();
    assert_eq!(sizes, vec![1, 1, 2], "each stream keeps its own prompts; the resumed session has two");
}

#[test]
fn two_processes_importing_into_one_database_do_not_lose_or_duplicate_data() {
    let (_g, top) = repo();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("data");
    {
        let mut s = Store::open(&root).unwrap();
        s.register(&git::locate(&top).unwrap(), true).unwrap();
    }
    let files: Vec<(PathBuf, Provider)> = [("codex", "f01"), ("codex", "f02"), ("codex", "f04"), ("claude", "f02")]
        .iter()
        .map(|(p, n)| {
            let f = dir.path().join(format!("{p}-{n}.jsonl"));
            fx(p, n, &top, &f);
            (f, if *p == "codex" { Provider::Codex } else { Provider::Claude })
        })
        .collect();
    let run = |files: Vec<(PathBuf, Provider)>, root: PathBuf| {
        std::thread::spawn(move || {
            let mut s = Store::open(&root).unwrap();
            for (f, p) in files {
                import_file(&mut s, p, &f).unwrap();
            }
        })
    };
    // both workers import ALL files concurrently (overlapping work)
    let a = run(files.iter().map(|(f, p)| (f.clone(), *p)).collect(), root.clone());
    let b = run(files.iter().rev().map(|(f, p)| (f.clone(), *p)).collect(), root.clone());
    a.join().unwrap();
    b.join().unwrap();
    let concurrent = Store::open(&root).unwrap();
    // baseline: sequential import into a fresh database
    let root2 = dir.path().join("data2");
    let mut s2 = Store::open(&root2).unwrap();
    s2.register(&git::locate(&top).unwrap(), true).unwrap();
    for (f, p) in &files {
        import_file(&mut s2, *p, f).unwrap();
    }
    assert_eq!(concurrent.count("events").unwrap(), s2.count("events").unwrap());
    assert_eq!(concurrent.count("source_records").unwrap(), s2.count("source_records").unwrap());
}
