use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use wai::ingest::{import_file, Provider};
use wai::provenance::{inspect, Comparison, FileReport, Side};
use wai::storage::Store;
use wai::git;

const CALC: &str = "def add(a, b):\n    return a + b\n\n\ndef sub(a, b):\n    return a - b\n\n\ndef mul(a, b):\n    return a * b\n";
const UTIL: &str = "def clamp(x, lo, hi):\n    return max(lo, min(x, hi))\n";
const DUP: &str = "x = 1\nprint(x)\n\nx = 1\nprint(x)\n";

struct Env {
    _repo: tempfile::TempDir,
    files: tempfile::TempDir,
    top: PathBuf,
    store: Store,
    wt: String,
}

fn g(top: &Path, args: &[&str]) {
    assert!(Command::new("git").current_dir(top).args(args).status().unwrap().success(), "{args:?}");
}

fn setup() -> Env {
    let repo = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(repo.path()).unwrap();
    g(&top, &["init", "-q", "-b", "main"]);
    g(&top, &["config", "user.email", "t@example.invalid"]);
    g(&top, &["config", "user.name", "T"]);
    fs::create_dir_all(top.join("src")).unwrap();
    fs::write(top.join("src/calc.py"), CALC).unwrap();
    fs::write(top.join("src/util.py"), UTIL).unwrap();
    fs::write(top.join("src/old.txt"), "obsolete\n").unwrap();
    fs::write(top.join("src/dup.py"), DUP).unwrap();
    g(&top, &["add", "-A"]);
    g(&top, &["commit", "-qm", "baseline"]);
    let mut store = Store::open_in_memory().unwrap();
    let wt = store.register(&git::locate(&top).unwrap(), true).unwrap().worktree_id;
    Env { _repo: repo, files: tempfile::tempdir().unwrap(), top, store, wt }
}

fn import(e: &mut Env, provider: &str, name: &str) {
    let raw = fs::read_to_string(format!("tests/fixtures/{provider}/{name}.jsonl")).unwrap();
    let f = e.files.path().join(format!("{provider}-{name}.jsonl"));
    fs::write(&f, raw.replace("__FX_CWD__", &e.top.to_string_lossy())).unwrap();
    let p = if provider == "codex" { Provider::Codex } else { Provider::Claude };
    let r = import_file(&mut e.store, p, &f).unwrap();
    assert!(r.diagnostics.is_empty(), "{:?}", r.diagnostics);
}

fn edit(e: &Env, file: &str, from: &str, to: &str) {
    let p = e.top.join(file);
    let s = fs::read_to_string(&p).unwrap();
    assert!(s.contains(from));
    fs::write(p, s.replacen(from, to, 1)).unwrap();
}

fn run(e: &Env) -> Comparison {
    inspect(&e.store, &e.wt, &e.top).unwrap()
}
fn file<'a>(c: &'a Comparison, path: &str, side: Side) -> &'a FileReport {
    c.files.iter().find(|f| f.path == path && f.side == side).unwrap_or_else(|| panic!("no {path} {side:?}: {:#?}", c.files.iter().map(|f| (&f.path, f.side)).collect::<Vec<_>>()))
}

#[test]
fn exact_reported_edit_is_inferred_never_observed_attribution() {
    for provider in ["codex", "claude"] {
        let mut e = setup();
        import(&mut e, provider, "f01");
        edit(&e, "src/calc.py", "def add(a, b):", "def add(a: int, b: int) -> int:");
        let c = run(&e);
        let f = file(&c, "src/calc.py", Side::Unstaged);
        assert_eq!(f.hunks.len(), 1, "{provider}");
        let claims = &f.hunks[0].claims;
        let m = claims.iter().find(|c| c.claim == "content_match").unwrap();
        assert_eq!(m.status, "observed");
        let a = claims.iter().find(|c| c.claim == "current_attribution").unwrap();
        assert_eq!((a.status, a.rule), ("inferred", "CP-03"), "{provider}");
        assert!(a.prompt.as_deref().unwrap().starts_with("In src/calc.py, add"), "{provider}");
        assert!(!a.evidence.is_empty() && a.evidence[0].provider.len() > 2);
        assert!(claims.iter().all(|c| !(c.claim == "current_attribution" && c.status == "observed")));
    }
}

#[test]
fn unrelated_manual_change_stays_unknown() {
    let mut e = setup();
    import(&mut e, "claude", "f01");
    edit(&e, "src/calc.py", "def add(a, b):", "def add(a: int, b: int) -> int:");
    edit(&e, "src/calc.py", "return a * b", "return b * a"); // human edit, no evidence
    let c = run(&e);
    let f = file(&c, "src/calc.py", Side::Unstaged);
    assert_eq!(f.hunks.len(), 2);
    let manual = f.hunks.iter().find(|h| h.block.added == ["    return b * a"]).unwrap();
    assert!(manual.unknown && manual.claims.is_empty());
    assert!(f.hunks.iter().any(|h| h.claims.iter().any(|c| c.claim == "current_attribution")));
}

#[test]
fn repeated_snippets_are_disambiguated_by_position() {
    for provider in ["codex", "claude"] {
        let mut e = setup();
        import(&mut e, provider, "f05"); // agent changed ONLY the second `x = 1`
        // the developer also changed the first occurrence identically
        fs::write(e.top.join("src/dup.py"), "x = 2\nprint(x)\n\nx = 2\nprint(x)\n").unwrap();
        let c = run(&e);
        let f = file(&c, "src/dup.py", Side::Unstaged);
        assert_eq!(f.hunks.len(), 2, "{provider}");
        let (first, second) = (&f.hunks[0], &f.hunks[1]);
        assert_eq!((first.block.old_pos, second.block.old_pos), (1, 4));
        assert!(second.claims.iter().any(|c| c.claim == "current_attribution" && c.reasons.contains(&"disambiguated_by_position")), "{provider}");
        assert!(!first.claims.iter().any(|c| c.claim == "current_attribution"), "first occurrence must not be attributed ({provider})");
        assert!(first.claims.iter().any(|c| c.rule == "CP-06" && c.reasons.contains(&"ambiguous_repeated_text")));
    }
}

#[test]
fn manual_overlap_defeats_exact_match_and_keeps_file_context() {
    let mut e = setup();
    import(&mut e, "codex", "f05");
    fs::write(e.top.join("src/dup.py"), "x = 1\nprint(x)\n\nx = 3\nprint(x)\n").unwrap(); // agent wrote 2, human changed to 3
    let c = run(&e);
    let f = file(&c, "src/dup.py", Side::Unstaged);
    assert!(f.hunks[0].unknown);
    assert!(f.file_claims.iter().any(|c| c.rule == "CP-04" && c.reasons.contains(&"reported_patch_not_in_current_diff")));
}

#[test]
fn shell_mediated_edit_is_file_candidate_only() {
    let mut e = setup();
    import(&mut e, "codex", "f04");
    fs::write(e.top.join("src/util.py"), format!("{UTIL}shellwrite\n")).unwrap();
    let c = run(&e);
    let f = file(&c, "src/util.py", Side::Unstaged);
    assert!(f.hunks[0].unknown, "no edit record exists for shell writes");
    assert!(f.file_claims.iter().any(|c| c.rule == "CP-04" && c.reasons.contains(&"shell_command_mentions_path")));
    assert!(f.hunks.iter().all(|h| h.claims.iter().all(|c| c.claim != "current_attribution")));
}

#[test]
fn staged_and_unstaged_are_separate_comparisons() {
    let mut e = setup();
    import(&mut e, "claude", "f01");
    edit(&e, "src/calc.py", "def add(a, b):", "def add(a: int, b: int) -> int:");
    g(&e.top, &["add", "src/calc.py"]);
    edit(&e, "src/calc.py", "return a - b", "return a - b  # sub"); // further unstaged change
    let c = run(&e);
    let staged = file(&c, "src/calc.py", Side::Staged);
    let unstaged = file(&c, "src/calc.py", Side::Unstaged);
    assert!(staged.hunks[0].claims.iter().any(|c| c.claim == "current_attribution"));
    assert!(unstaged.hunks[0].unknown);
    let before = c.id.clone();
    assert_eq!(run(&e).id, before, "same state, same comparison id");
    edit(&e, "src/calc.py", "return a * b", "return a * b  # mul");
    assert_ne!(run(&e).id, before, "state change invalidates the comparison");
}

#[test]
fn created_untracked_file_matches_reported_content() {
    let mut e = setup();
    import(&mut e, "claude", "f02");
    fs::write(e.top.join("src/new.py"), "def hello():\n    return 'hi'\n").unwrap();
    let c = run(&e);
    let f = file(&c, "src/new.py", Side::Untracked);
    assert!(f.file_claims.iter().any(|c| c.claim == "current_attribution" && c.status == "inferred"), "{f:#?}");
    // different content -> only a file candidate
    fs::write(e.top.join("src/new.py"), "def hello():\n    return 'changed'\n").unwrap();
    let f2 = file(&run(&e), "src/new.py", Side::Untracked).clone();
    assert!(f2.file_claims.iter().all(|c| c.claim != "current_attribution"));
    assert!(f2.file_claims.iter().any(|c| c.rule == "CP-04"));
}

#[test]
fn denied_edit_is_listed_as_attempt_and_never_attributes() {
    let mut e = setup();
    import(&mut e, "claude", "f03");
    edit(&e, "src/calc.py", "return a * b", "return b * a"); // identical change made by hand
    let c = run(&e);
    assert!(c.attempts.iter().any(|a| a.path == "src/calc.py" && a.outcome == "denied"));
    let f = file(&c, "src/calc.py", Side::Unstaged);
    assert!(f.hunks[0].unknown, "denied request must not attribute a matching manual edit");
}

#[test]
fn read_only_inspection_does_not_mutate_the_repository() {
    let mut e = setup();
    import(&mut e, "codex", "f01");
    edit(&e, "src/calc.py", "def add(a, b):", "def add(a: int, b: int) -> int:");
    let idx = fs::read(e.top.join(".git/index")).unwrap();
    let wt = fs::read(e.top.join("src/calc.py")).unwrap();
    run(&e);
    assert_eq!(fs::read(e.top.join(".git/index")).unwrap(), idx);
    assert_eq!(fs::read(e.top.join("src/calc.py")).unwrap(), wt);
}
