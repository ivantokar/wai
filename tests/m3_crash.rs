//! AC-14: a hard kill in the middle of an import must lose nothing and duplicate nothing on retry.
use std::fs;
use std::process::{Command, Stdio};
use std::time::Duration;
use wai::storage::Store;

fn repo() -> (tempfile::TempDir, std::path::PathBuf) {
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

fn wai(root: &std::path::Path, top: &std::path::Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_wai"));
    c.env("WAI_DATA_ROOT", root).arg("-C").arg(top).args(args).stdout(Stdio::null()).stderr(Stdio::null());
    c
}

#[test]
fn killed_import_resumes_to_exactly_the_uninterrupted_result() {
    let (_g, top) = repo();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("big.jsonl");
    let mut text = String::new();
    for i in 0..6000 {
        text.push_str(&format!("{{\"type\":\"user\",\"cwd\":{:?},\"uuid\":\"u{i}\",\"sessionId\":\"s\",\"message\":{{\"role\":\"user\",\"content\":\"prompt number {i}\"}}}}\n", top));
    }
    fs::write(&file, &text).unwrap();
    let args = ["import", "--provider", "claude", "--file", file.to_str().unwrap()];

    let reference = dir.path().join("ref");
    assert!(wai(&reference, &top, &["register", "--yes"]).status().unwrap().success());
    assert!(wai(&reference, &top, &args).status().unwrap().success());
    let expected = Store::open(&reference).unwrap().count("events").unwrap();
    assert_eq!(expected, 6000);

    let crashed = dir.path().join("crashed");
    assert!(wai(&crashed, &top, &["register", "--yes"]).status().unwrap().success());
    let mut killed_midway = false;
    for delay_ms in [20u64, 60, 120] {
        let mut child = wai(&crashed, &top, &args).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(delay_ms));
        if child.try_wait().unwrap().is_none() {
            child.kill().unwrap(); // SIGKILL: no cleanup runs
            killed_midway = true;
        }
        let _ = child.wait();
        let n = Store::open(&crashed).unwrap().count("events").unwrap();
        assert!(n <= expected, "never more than the source contains (after kill: {n})");
    }
    assert!(killed_midway, "the import must still be running when killed, otherwise this test proves nothing");
    assert!(wai(&crashed, &top, &args).status().unwrap().success());
    let s = Store::open(&crashed).unwrap();
    assert_eq!(s.count("events").unwrap(), expected);
    assert_eq!(s.count("source_records").unwrap(), 6000);
    assert_eq!(s.checkpoint(&latest_stream(&crashed)).unwrap().unwrap().0, 6000);
}

fn latest_stream(root: &std::path::Path) -> String {
    let out = Command::new("sqlite3").arg(root.join("wai.sqlite3")).arg("select id from source_streams limit 1").output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}
