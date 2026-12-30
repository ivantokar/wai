//! Terminal output design language shared by the CLI, the guided setup and the TUI.
//!
//! The vocabulary (status symbols `[✓] [✗] [!] [i]`, numbered steps, sections, next steps) follows the
//! maintainer's Swift `Prompt` library. That library is macOS-only Swift and cannot be linked into this
//! portable Rust binary, so the design is reproduced here without any new dependency.
//!
//! Rule: pretty on a terminal, stable plain text when piped. Colour is off for pipes, `NO_COLOR` and
//! `TERM=dumb`; nothing here ever changes what machine-readable (`--json`) output contains.
use std::io::IsTerminal;

#[derive(Clone, Copy)]
pub struct Ui {
    pub color: bool,
}

fn enabled(is_tty: bool) -> bool {
    is_tty && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()) && std::env::var("TERM").map_or(true, |t| t != "dumb")
}

impl Ui {
    pub fn stdout() -> Ui {
        Ui { color: enabled(std::io::stdout().is_terminal()) }
    }
    pub fn stderr() -> Ui {
        Ui { color: enabled(std::io::stderr().is_terminal()) }
    }

    fn paint(&self, code: &str, s: &str) -> String {
        if self.color { format!("\x1b[{code}m{s}\x1b[0m") } else { s.to_string() }
    }
    pub fn bold(&self, s: &str) -> String {
        self.paint("1", s)
    }
    pub fn dim(&self, s: &str) -> String {
        self.paint("2", s)
    }
    pub fn accent(&self, s: &str) -> String {
        self.paint("36", s)
    }
    pub fn green(&self, s: &str) -> String {
        self.paint("32", s)
    }
    pub fn yellow(&self, s: &str) -> String {
        self.paint("33", s)
    }
    pub fn red(&self, s: &str) -> String {
        self.paint("31", s)
    }

    pub fn ok(&self, msg: &str) -> String {
        format!("{} {msg}", self.green("[✓]"))
    }
    pub fn warn(&self, msg: &str) -> String {
        format!("{} {msg}", self.yellow("[!]"))
    }
    pub fn err(&self, msg: &str) -> String {
        format!("{} {msg}", self.red("[✗]"))
    }
    pub fn info(&self, msg: &str) -> String {
        format!("{} {msg}", self.accent("[i]"))
    }
    /// `[1] Register this checkout`
    pub fn step(&self, n: usize, msg: &str) -> String {
        format!("{} {}", self.accent(&self.bold(&format!("[{n}]"))), self.bold(msg))
    }
    /// The product mark: text only, with a cursor.
    pub fn logo(&self) -> String {
        format!("{}{}", self.bold("wai"), self.accent("_"))
    }
    pub fn kv(&self, label: &str, value: &str) -> String {
        format!("  {} {value}", self.dim(&format!("{label:<10}")))
    }
    pub fn next_steps(&self, steps: &[&str]) -> String {
        let mut out = format!("\n{}\n", self.bold("Next"));
        for s in steps {
            out.push_str(&format!("  {} {s}\n", self.accent("→")));
        }
        out
    }

    /// Question line for a yes/no prompt: `? Register this checkout? [y/N]`
    pub fn confirm_prompt(&self, question: &str, default_yes: bool) -> String {
        format!("{} {} {}", self.accent("?"), self.bold(question), self.dim(if default_yes { "[Y/n]" } else { "[y/N]" }))
    }

    /// Colour the structure of `wai changes` output without changing its text: file lines bold,
    /// observed claims green, inferred and candidate claims yellow, unknown dim.
    pub fn changes(&self, text: &str) -> String {
        if !self.color {
            return text.to_string();
        }
        text.lines()
            .map(|l| {
                let t = l.trim_start();
                if !l.starts_with(' ') && !l.starts_with("comparison") && !l.starts_with("no changes") {
                    self.bold(l)
                } else if t.starts_with("unknown") {
                    self.dim(l)
                } else if t.contains("[observed") {
                    self.green(l)
                } else if t.contains("[inferred") {
                    self.yellow(l)
                } else if t.starts_with("source:") || t.starts_with("prompt:") || t.starts_with("why:") {
                    self.dim(l)
                } else {
                    l.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_when_colour_is_off_and_symbols_are_stable() {
        let u = Ui { color: false };
        assert_eq!(u.ok("done"), "[✓] done");
        assert_eq!(u.err("bad"), "[✗] bad");
        assert_eq!(u.warn("careful"), "[!] careful");
        assert_eq!(u.info("fyi"), "[i] fyi");
        assert_eq!(u.step(2, "Import"), "[2] Import");
        assert_eq!(u.confirm_prompt("Go?", false), "? Go? [y/N]");
        assert_eq!(u.changes("a.rs (unstaged)\n  hunk 1\n"), "a.rs (unstaged)\n  hunk 1\n");
    }

    #[test]
    fn colour_never_alters_the_text() {
        let u = Ui { color: true };
        let strip = |s: String| {
            let mut out = String::new();
            let mut it = s.chars();
            while let Some(c) = it.next() {
                if c == '\x1b' {
                    for d in it.by_ref() {
                        if d == 'm' {
                            break;
                        }
                    }
                } else {
                    out.push(c);
                }
            }
            out
        };
        let sample = "comparison abc\nsrc/a.rs (unstaged)\n  hunk 1\n    content_match [observed; exact-lines] x\n    current_attribution [inferred; CP-03] y\n    unknown: nothing\n";
        assert_eq!(strip(u.changes(sample)), sample);
        assert!(u.changes(sample).contains("\x1b[32m"), "observed is green");
    }
}
