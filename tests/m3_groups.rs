//! AC-12: groups from chosen repositories, including new candidates, without implicit registration.
use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use wai::git;
use wai::storage::Store;

fn mk(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    for a in [&["init", "-q", "-b", "main"][..], &["config", "user.email", "t@example.invalid"], &["config", "user.name", "T"]] {
        assert!(Command::new("git").current_dir(dir).args(a).status().unwrap().success());
    }
    fs::write(dir.join("f"), "x").unwrap();
    for a in [&["add", "-A"][..], &["commit", "-qm", "b"]] {
        assert!(Command::new("git").current_dir(dir).args(a).status().unwrap().success());
    }
}

fn wai(data: &Path, cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wai")).env("WAI_DATA_ROOT", data).arg("-C").arg(cwd).args(args).output().unwrap()
}
fn ok(o: &Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn discovery_is_bounded_skips_noise_and_registers_nothing() {
    let root = tempfile::tempdir().unwrap();
    let r = fs::canonicalize(root.path()).unwrap();
    mk(&r.join("frontend"));
    mk(&r.join("backend"));
    mk(&r.join("infra/cdk"));
    mk(&r.join("node_modules/pkg")); // skipped directory
    mk(&r.join(".hidden/repo")); // hidden
    mk(&r.join("a/b/c/d/deep")); // beyond the default depth
    let d = git::discover(&r, 2).unwrap();
    let names: Vec<String> = d.candidates.iter().map(|p| p.strip_prefix(&r).unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(names, vec!["backend", "frontend", "infra/cdk"]);
    assert!(!d.truncated);
    assert!(git::discover(&r, 6).unwrap().candidates.iter().any(|p| p.ends_with("a/b/c/d/deep")));
    let data = tempfile::tempdir().unwrap();
    let out = ok(&wai(data.path(), &r, &["discover", "."]));
    assert!(out.lines().all(|l| l.starts_with("new\t")));
    let s = Store::open(&data.path().join("")).unwrap();
    assert_eq!(s.count("projects").unwrap(), 0, "discovery must register nothing");
}

#[test]
fn only_explicitly_approved_candidates_are_registered_and_grouped() {
    let root = tempfile::tempdir().unwrap();
    let r = fs::canonicalize(root.path()).unwrap();
    for n in ["frontend", "backend", "infra"] {
        mk(&r.join(n));
    }
    let data = tempfile::tempdir().unwrap();
    let d = data.path();
    ok(&wai(d, &r, &["group", "create", "product"]));
    ok(&wai(d, &r.join("frontend"), &["register", "--yes"])); // one already registered

    // an unregistered candidate is refused, and nothing changes
    let o = wai(d, &r, &["group", "add", "product", "frontend", "backend"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("not registered"));
    // --register alone is not consent either
    assert!(!wai(d, &r, &["group", "add", "product", "frontend", "backend", "--register"]).status.success());
    {
        let s = Store::open(d).unwrap();
        assert_eq!(s.count("projects").unwrap(), 1, "rejected selection must not register or add anything");
        assert!(s.groups().unwrap().iter().all(|(_, m)| m.is_empty()));
    }
    // explicit approval of exactly two: frontend (registered) and backend (new). infra is left alone.
    ok(&wai(d, &r, &["group", "add", "product", "frontend", "backend", "--register", "--yes"]));
    let s = Store::open(d).unwrap();
    assert_eq!(s.count("projects").unwrap(), 2);
    assert_eq!(s.groups().unwrap()[0].1.len(), 2);
    let infra = git::locate(&r.join("infra")).unwrap();
    drop(s);
    let mut s = Store::open(d).unwrap();
    assert!(s.register(&infra, false).is_err(), "unselected candidate stays unregistered");
    // group changes show members independently with repository labels
    let out = ok(&wai(d, &r, &["changes", "--group", "product"]));
    assert_eq!(out.matches("== ").count(), 2, "{out}"); // two '== path ==' headers (each has two markers)
    assert!(out.contains("frontend") && out.contains("backend") && !out.contains("infra"));
    // removing the group keeps registrations
    ok(&wai(d, &r, &["group", "delete", "product"]));
    assert_eq!(Store::open(d).unwrap().count("projects").unwrap(), 2);
}

#[test]
fn group_graph_is_independent_per_checkout_and_never_links_repositories() {
    let root = tempfile::tempdir().unwrap();
    let r = fs::canonicalize(root.path()).unwrap();
    for n in ["frontend", "backend"] {
        mk(&r.join(n));
    }
    fs::write(r.join("frontend/f"), "changed").unwrap(); // only frontend has this file changed
    let data = tempfile::tempdir().unwrap();
    let d = data.path();
    ok(&wai(d, &r, &["group", "create", "product"]));
    ok(&wai(d, &r, &["group", "add", "product", "frontend", "backend", "--register", "--yes"]));
    let out = ok(&wai(d, &r, &["graph", "--group", "product", "--file", "f"]));
    assert_eq!(out.matches("== ").count(), 2, "{out}");
    assert!(out.contains("frontend") && out.contains("backend"));
    assert!(out.contains("nothing links evidence across repositories"));
    let j: serde_json::Value = serde_json::from_str(&ok(&wai(d, &r, &["graph", "--group", "product", "--file", "f", "--json"]))).unwrap();
    let arr = j.as_array().unwrap();
    assert_eq!(arr.len(), 2);
    assert!(arr.iter().all(|m| m.get("graph").is_some() || m.get("error").is_some()));
    // an unknown group is an error, not an empty success
    assert!(!wai(d, &r, &["graph", "--group", "missing", "--file", "f"]).status.success());
}
