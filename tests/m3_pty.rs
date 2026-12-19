//! AC-18: the terminal is restored on handled exits. Runs the real binary under a pseudo-terminal.
use std::process::Command;

const DRIVER: &str = r#"
import os, pty, sys, time, select, fcntl, termios, struct
exe, cwd, data, key = sys.argv[1:5]
pid, fd = pty.fork()
if pid == 0:
    fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack('HHHH', 24, 100, 0, 0))
    os.environ["WAI_DATA_ROOT"] = data
    os.execv(exe, [exe, "-C", cwd, "tui"])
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
os.write(fd, key.encode())
drain(1.0)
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
    for key in ["q", "\u{1b}"] {
        let out = Command::new(py)
            .args(["-c", DRIVER, env!("CARGO_BIN_EXE_wai"), repo.to_str().unwrap(), data.to_str().unwrap(), key])
            .output()
            .unwrap();
        assert!(out.status.success(), "exit status {:?}, stderr {}", out.status.code(), String::from_utf8_lossy(&out.stderr));
        let s = String::from_utf8_lossy(&out.stdout);
        assert!(s.contains("\u{1b}[?1049h"), "TUI should enter the alternate screen");
        assert!(s.contains("\u{1b}[?1049l"), "alternate screen must be left on exit (key {key:?})");
        // blank cells are not rewritten, so words arrive separated by cursor moves: check tokens
        assert!(s.contains("checkout") && s.contains("Evidence"), "clean tree state is shown");
    }
}
