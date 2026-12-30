//! AC-18: the terminal is restored on handled exits. Runs the real binary under a pseudo-terminal.
use std::process::Command;

const DRIVER: &str = r#"
import os, pty, sys, time, select, fcntl, termios, struct
import json
exe, cwd, data = sys.argv[1:4]
keys = json.loads(sys.argv[4])
pid, fd = pty.fork()
if pid == 0:
    fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack('HHHH', 24, 100, 0, 0))
    os.environ["WAI_DATA_ROOT"] = data
    os.execv(exe, [exe, "-C", cwd])
import signal
def bail(*_):
    os.kill(pid, 9)  # a stuck program must fail the test, never hang it
    sys.exit(98)
signal.signal(signal.SIGALRM, bail)
signal.alarm(40)
out = b""
def drain(t):
    global out
    end = time.time() + t
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.05)
        if r:
            try:
                d = os.read(fd, 65536)
            except OSError:
                return
            if not d:
                return
            out += d
drain(1.0)
for k in keys:
    os.write(fd, k.encode())
    drain(0.6)
_, status = os.waitpid(pid, 0)
sys.stdout.buffer.write(out)
sys.exit(os.WEXITSTATUS(status) if os.WIFEXITED(status) else 99)
"#;

fn python() -> Option<&'static str> {
    ["python3", "python"].into_iter().find(|p| Command::new(p).arg("--version").output().is_ok())
}

#[test]
fn tui_leaves_the_alternate_screen_and_exits_cleanly_on_q_and_esc() {
    let Some(py) = python() else { return };
    let d = tempfile::tempdir().unwrap();
    let repo = d.path().join("r");
    std::fs::create_dir_all(&repo).unwrap();
    for a in [&["init", "-q", "-b", "main"][..], &["config", "user.email", "t@example.invalid"], &["config", "user.name", "T"]] {
        assert!(Command::new("git").current_dir(&repo).args(a).status().unwrap().success());
    }
    std::fs::write(repo.join("f"), "x").unwrap();
    for a in [&["add", "-A"][..], &["commit", "-qm", "b"]] {
        assert!(Command::new("git").current_dir(&repo).args(a).status().unwrap().success());
    }
    let data = d.path().join("data");
    assert!(Command::new(env!("CARGO_BIN_EXE_wai")).env("WAI_DATA_ROOT", &data).arg("-C").arg(&repo).args(["register", "--yes"]).status().unwrap().success());
    // each case is a key sequence; the last key must end the program
    for keys in [r#"["q"]"#, r#"["\u001b"]"#, r#"["\u0006", "retry", "\r", "\u001b", "q"]"#, r#"["\u0006", "\u0006", "q"]"#] {
        let out = Command::new(py)
            .args(["-c", DRIVER, env!("CARGO_BIN_EXE_wai"), repo.to_str().unwrap(), data.to_str().unwrap(), keys])
            .output()
            .unwrap();
        assert!(out.status.success(), "exit status {:?}, stderr {}", out.status.code(), String::from_utf8_lossy(&out.stderr));
        let s = String::from_utf8_lossy(&out.stdout);
        assert!(s.contains("\u{1b}[?1049h"), "TUI should enter the alternate screen");
        assert!(s.contains("\u{1b}[?1049l"), "alternate screen must be left on exit (keys {keys})");
        // blank cells are not rewritten, so words arrive separated by cursor moves: check tokens
        assert!(s.contains("checkout") && s.contains("Evidence"), "clean tree state is shown");
        if keys.contains("retry") {
            // typed characters are repainted one cell at a time, so check the result of running the query
            assert!(s.contains("Source") && s.contains("No match in retained evidence"), "search screen opened and ran the query: {s:?}");
        }
    }
}

#[test]
fn graph_view_opens_on_a_real_change_and_the_terminal_is_restored() {
    let Some(py) = python() else { return };
    let d = tempfile::tempdir().unwrap();
    let repo = d.path().join("r");
    std::fs::create_dir_all(&repo).unwrap();
    for a in [&["init", "-q", "-b", "main"][..], &["config", "user.email", "t@example.invalid"], &["config", "user.name", "T"]] {
        assert!(Command::new("git").current_dir(&repo).args(a).status().unwrap().success());
    }
    std::fs::write(repo.join("f"), "one\n").unwrap();
    for a in [&["add", "-A"][..], &["commit", "-qm", "b"]] {
        assert!(Command::new("git").current_dir(&repo).args(a).status().unwrap().success());
    }
    std::fs::write(repo.join("f"), "two\n").unwrap(); // a change nothing explains
    let data = d.path().join("data");
    assert!(Command::new(env!("CARGO_BIN_EXE_wai")).env("WAI_DATA_ROOT", &data).arg("-C").arg(&repo).args(["register", "--yes"]).status().unwrap().success());
    // file row -> graph -> back -> hunk row -> graph -> back -> quit
    for keys in [r#"["g", "\u001b", "q"]"#, r#"["j", "g", "\r", "\u001b", "\u001b", "q"]"#] {
        let out = Command::new(py)
            .args(["-c", DRIVER, env!("CARGO_BIN_EXE_wai"), repo.to_str().unwrap(), data.to_str().unwrap(), keys])
            .output()
            .unwrap();
        assert!(out.status.success(), "exit status {:?} for {keys}, stderr {}", out.status.code(), String::from_utf8_lossy(&out.stderr));
        let s = String::from_utf8_lossy(&out.stdout);
        assert!(s.contains("Claim") && s.contains("Evidence"), "graph screen drawn for {keys}: {s:?}");
        assert!(s.contains("\u{1b}[?1049l"), "alternate screen left for {keys}");
    }
}

#[test]
fn bare_wai_guides_first_run_then_opens_the_view_and_asks_before_anything_is_collected() {
    let Some(py) = python() else { return };
    let d = tempfile::tempdir().unwrap();
    let repo = d.path().join("r");
    std::fs::create_dir_all(&repo).unwrap();
    for a in [&["init", "-q", "-b", "main"][..], &["config", "user.email", "t@example.invalid"], &["config", "user.name", "T"]] {
        assert!(Command::new("git").current_dir(&repo).args(a).status().unwrap().success());
    }
    std::fs::write(repo.join("f"), "x").unwrap();
    for a in [&["add", "-A"][..], &["commit", "-qm", "b"]] {
        assert!(Command::new("git").current_dir(&repo).args(a).status().unwrap().success());
    }
    let home = d.path().join("home"); // hook prompt must never reach a real agent configuration
    std::fs::create_dir_all(home.join(".claude")).unwrap(); // Claude Code is "installed", so live capture is offered
    std::fs::create_dir_all(home.join(".codex")).unwrap();
    let wai = env!("CARGO_BIN_EXE_wai");
    let run = |data: &std::path::Path, keys: &str| {
        Command::new(py)
            .env("HOME", &home)
            .env_remove("CLAUDE_CONFIG_DIR") // never let a test reach a real agent configuration
            .env_remove("CODEX_HOME")
            .args(["-c", DRIVER, wai, repo.to_str().unwrap(), data.to_str().unwrap(), keys])
            .output()
            .unwrap()
    };
    let status = |data: &std::path::Path| {
        let o = Command::new(wai).env("WAI_DATA_ROOT", data).arg("-C").arg(&repo).arg("status").output().unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned()
    };

    // declining the first question registers nothing and exits
    let declined = d.path().join("declined");
    let out = run(&declined, r#"["n\r"]"#);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("Not registered"));
    assert_eq!(status(&declined).trim(), "", "nothing registered after declining");

    // register yes, import yes (nothing to import under a temp HOME), both live-capture offers no, then the view; q quits
    let accepted = d.path().join("accepted");
    let out = run(&accepted, r#"["y\r", "y\r", "n\r", "n\r", "q"]"#);
    assert!(out.status.success(), "stderr {}", String::from_utf8_lossy(&out.stderr));
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("Registered") && s.contains("Live capture"), "wizard registers after consent and offers live capture: {s:?}");
    assert!(s.contains("\u{1b}[?1049h") && s.contains("\u{1b}[?1049l"), "view opened and left after the wizard");
    assert!(status(&accepted).contains(repo.file_name().unwrap().to_str().unwrap()));
    assert!(!home.join(".claude/settings.json").exists() && !home.join(".codex/hooks.json").exists(), "declining live capture leaves agent configuration untouched");

    // accepting both agents writes both hook files, and Codex's trust step is explained
    let both = d.path().join("both");
    let out = run(&both, r#"["y\r", "y\r", "y\r", "y\r", "q"]"#);
    assert!(out.status.success(), "stderr {}", String::from_utf8_lossy(&out.stderr));
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("Claude Code") && s.contains("Codex") && s.contains("trust"), "both agents offered, Codex trust explained: {s:?}");
    for f in [".claude/settings.json", ".codex/hooks.json"] {
        let body = std::fs::read_to_string(home.join(f)).unwrap_or_default();
        assert!(body.contains("capture"), "{f} gained a Wai hook: {body}");
    }
}

#[test]
fn without_a_terminal_bare_wai_prints_help_and_the_tui_subcommand_is_gone() {
    let wai = env!("CARGO_BIN_EXE_wai");
    let out = Command::new(wai).stdin(std::process::Stdio::null()).output().unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("Usage: wai"));
    let out = Command::new(wai).arg("tui").output().unwrap();
    assert!(!out.status.success(), "`wai tui` no longer exists");
}

#[test]
fn every_view_and_key_works_in_the_real_binary_and_the_terminal_is_restored() {
    let Some(py) = python() else { return };
    let d = tempfile::tempdir().unwrap();
    let repo = d.path().join("r");
    std::fs::create_dir_all(&repo).unwrap();
    for a in [&["init", "-q", "-b", "main"][..], &["config", "user.email", "t@example.invalid"], &["config", "user.name", "T"]] {
        assert!(Command::new("git").current_dir(&repo).args(a).status().unwrap().success());
    }
    std::fs::write(repo.join("main.rs"), "fn main() {\n    println!(\"a\");\n}\n").unwrap();
    for a in [&["add", "-A"][..], &["commit", "-qm", "first commit"]] {
        assert!(Command::new("git").current_dir(&repo).args(a).status().unwrap().success());
    }
    std::fs::write(repo.join("main.rs"), "fn main() {\n    println!(\"b\");\n}\n").unwrap(); // an unexplained change
    let data = d.path().join("data");
    assert!(Command::new(env!("CARGO_BIN_EXE_wai")).env("WAI_DATA_ROOT", &data).arg("-C").arg(&repo).args(["register", "--yes"]).status().unwrap().success());
    // Tab to Commits, open the commit, Esc back, Tab to Sessions, Shift+Tab, 1, help on and off, search and back,
    // `s` with no evidence, refresh, page keys, then quit
    let keys = r#"["\t", "\r", "\u001b", "\t", "\u001b[Z", "1", "?", "?", "/", "\u001b", "s", "r", "\u0004", "\u0015", "q"]"#;
    let out = Command::new(py)
        .env("HOME", d.path())
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .args(["-c", DRIVER, env!("CARGO_BIN_EXE_wai"), repo.to_str().unwrap(), data.to_str().unwrap(), keys])
        .output()
        .unwrap();
    assert!(out.status.success(), "exit {:?}, stderr {}", out.status.code(), String::from_utf8_lossy(&out.stderr));
    let s = String::from_utf8_lossy(&out.stdout);
    for token in ["Commits", "Sessions", "first", "Keys", "Search"] {
        assert!(s.contains(token), "screen never showed {token:?}");
    }
    assert!(s.contains("\u{1b}[?1049l"), "alternate screen left");
}
