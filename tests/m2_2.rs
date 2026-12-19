use std::fs;
use std::path::PathBuf;
use std::process::Command;
use wai::git;
use wai::ingest::{import_file, Provider};
use wai::provenance::inspect;
use wai::storage::Store;

fn repo(file: &str, content: &str) -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let p = fs::canonicalize(d.path()).unwrap();
    for a in [&["init", "-q", "-b", "main"][..], &["config", "user.email", "t@example.invalid"], &["config", "user.name", "T"]] {
        assert!(Command::new("git").current_dir(&p).args(a).status().unwrap().success());
    }
    fs::create_dir_all(p.join("src")).unwrap();
    fs::write(p.join(file), content).unwrap();
    for a in [&["add", "-A"][..], &["commit", "-qm", "b"]] {
        assert!(Command::new("git").current_dir(&p).args(a).status().unwrap().success());
    }
    (d, p)
}

const CALC: &str = "def add(a, b):\n    return a + b\n";

#[test]
fn groups_are_independent_labels_over_registered_repositories() {
    let (_a, front) = repo("src/calc.py", CALC);
    let (_b, back) = repo("src/calc.py", CALC); // same relative filename in both members
    let dir = tempfile::tempdir().unwrap();
    let mut s = Store::open_in_memory().unwrap();
    let fr = s.register(&git::locate(&front).unwrap(), true).unwrap();
    let bk = s.register(&git::locate(&back).unwrap(), true).unwrap();
    // an agent session happened only in `front`
    let raw = fs::read_to_string("tests/fixtures/codex/f01.jsonl").unwrap();
    let f = dir.path().join("s.jsonl");
    fs::write(&f, raw.replace("__FX_CWD__", &front.to_string_lossy())).unwrap();
    import_file(&mut s, Provider::Codex, &f).unwrap();
    let keys_before = s.event_rows(None).unwrap();

    s.create_group("product").unwrap();
    assert!(s.create_group("PRODUCT").is_err(), "names are unique, case-insensitive");
    assert!(s.add_to_group("product", &fr.project_id).unwrap());
    assert!(!s.add_to_group("product", &fr.project_id).unwrap(), "idempotent");
    s.add_to_group("product", &bk.project_id).unwrap();
    assert_eq!(s.event_rows(None).unwrap(), keys_before, "membership never changes event identity");

    // identical edit in both worktrees
    for p in [&front, &back] {
        fs::write(p.join("src/calc.py"), "def add(a: int, b: int) -> int:\n    return a + b\n").unwrap();
    }
    let members = s.group_worktrees("product").unwrap();
    assert_eq!(members.len(), 2);
    let mut attributed = Vec::new();
    for (_, wt, top) in &members {
        let c = inspect(&s, wt, top).unwrap();
        let f = c.files.iter().find(|f| f.path == "src/calc.py").unwrap();
        attributed.push((top.clone(), f.hunks[0].claims.iter().any(|c| c.claim == "current_attribution")));
    }
    assert!(attributed.contains(&(front.clone(), true)));
    assert!(attributed.contains(&(back.clone(), false)), "evidence from one member never attributes changes in another");

    s.remove_from_group("product", &bk.project_id).unwrap();
    assert_eq!(s.group_worktrees("product").unwrap().len(), 1);
    s.delete_group("product").unwrap();
    assert!(s.groups().unwrap().is_empty());
    assert_eq!(s.count("projects").unwrap(), 2, "group removal keeps repositories");
    assert_eq!(s.event_rows(None).unwrap(), keys_before, "and keeps history");
}

#[test]
fn membership_requires_an_existing_group_and_registration_is_never_implicit() {
    let (_a, r) = repo("f", "x");
    let mut s = Store::open_in_memory().unwrap();
    assert!(s.add_to_group("nope", "p").is_err());
    let loc = git::locate(&r).unwrap();
    assert!(s.register(&loc, false).is_err());
    assert_eq!(s.count("projects").unwrap(), 0);
    s.create_group("g").unwrap();
    assert_eq!(s.groups().unwrap(), vec![("g".to_string(), vec![])]);
}

#[test]
fn project_in_two_groups_and_group_survives_project_listing() {
    let (_a, r) = repo("f", "x");
    let mut s = Store::open_in_memory().unwrap();
    let reg = s.register(&git::locate(&r).unwrap(), true).unwrap();
    for g in ["a", "b"] {
        s.create_group(g).unwrap();
        s.add_to_group(g, &reg.project_id).unwrap();
    }
    assert_eq!(s.groups().unwrap().iter().filter(|(_, m)| m.len() == 1).count(), 2);
}
