//! Best-effort extraction of file *write targets* from a shell command line (CP-08 evidence).
//!
//! This is a conservative lexer, not a shell. It understands quoting, escapes, separators
//! (`; && || | &` and newlines), redirections and heredocs, and a fixed set of commands that write
//! files. Anything it cannot resolve to a literal path (variables, command substitution, globs, `~`)
//! is never guessed: it is skipped and counted in `unresolved`. The result is evidence that a command
//! *named* a path as a write target, never proof that the file's current content came from it.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Write {
    pub target: String,
    /// redirect, tee, in_place_edit, move_destination, move_source, copy_destination, remove, touch,
    /// truncate, dd_output, restore
    pub kind: &'static str,
    /// false for a relative target after a `cd` whose destination is not a literal path: it cannot
    /// be tied to any directory and must not be matched
    pub resolved: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Targets {
    pub writes: Vec<Write>,
    /// the command contains a `cd`/`pushd`
    pub changes_dir: bool,
    /// targets that were present but not literal (variables, globs, substitutions, `~`)
    pub unresolved: usize,
}

#[derive(Debug, Clone)]
struct Word {
    text: String,
    dynamic: bool,
}

#[derive(Default)]
struct Segment {
    words: Vec<Word>,
    redirects: Vec<Word>,
}

struct Lexer<'a> {
    s: &'a [char],
    i: usize,
}

impl Lexer<'_> {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }

    fn at(&self, off: usize) -> Option<char> {
        self.s.get(self.i + off).copied()
    }

    fn skip_blanks(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t')) {
            self.i += 1;
        }
    }

    /// Read one word up to an unquoted blank or operator character.
    fn word(&mut self) -> Option<Word> {
        self.skip_blanks();
        let mut text = String::new();
        let mut dynamic = false;
        let mut any = false;
        while let Some(c) = self.peek() {
            match c {
                ' ' | '\t' | '\n' | ';' | '|' | '&' | '<' | '>' | '(' | ')' => break,
                '\\' => {
                    any = true;
                    self.i += 1;
                    if let Some(n) = self.peek() {
                        if n != '\n' {
                            text.push(n);
                        }
                        self.i += 1;
                    }
                }
                '\'' => {
                    any = true;
                    self.i += 1;
                    while let Some(n) = self.peek() {
                        self.i += 1;
                        if n == '\'' {
                            break;
                        }
                        text.push(n);
                    }
                }
                '"' => {
                    any = true;
                    self.i += 1;
                    while let Some(n) = self.peek() {
                        self.i += 1;
                        match n {
                            '"' => break,
                            '\\' => {
                                if let Some(m) = self.peek() {
                                    self.i += 1;
                                    if matches!(m, '"' | '\\' | '$' | '`') {
                                        text.push(m);
                                    } else {
                                        text.push('\\');
                                        text.push(m);
                                    }
                                }
                            }
                            '$' | '`' => {
                                dynamic = true;
                                text.push(n);
                            }
                            _ => text.push(n),
                        }
                    }
                }
                '$' | '`' | '*' | '?' | '[' | '{' => {
                    any = true;
                    dynamic = true;
                    text.push(c);
                    self.i += 1;
                }
                '~' if text.is_empty() => {
                    any = true;
                    dynamic = true;
                    text.push(c);
                    self.i += 1;
                }
                _ => {
                    any = true;
                    text.push(c);
                    self.i += 1;
                }
            }
        }
        any.then_some(Word { text, dynamic })
    }
}

fn lex(cmd: &str) -> Vec<Segment> {
    let chars: Vec<char> = cmd.chars().collect();
    let mut lx = Lexer { s: &chars, i: 0 };
    let mut segs = vec![Segment::default()];
    let mut pending_heredocs: Vec<(String, bool)> = Vec::new();
    loop {
        lx.skip_blanks();
        let Some(c) = lx.peek() else { break };
        match c {
            '\n' => {
                lx.i += 1;
                // consume heredoc bodies that started on the line that just ended
                for (delim, strip_tabs) in std::mem::take(&mut pending_heredocs) {
                    while lx.i < chars.len() {
                        let start = lx.i;
                        while lx.i < chars.len() && chars[lx.i] != '\n' {
                            lx.i += 1;
                        }
                        let line: String = chars[start..lx.i].iter().collect();
                        if lx.i < chars.len() {
                            lx.i += 1;
                        }
                        let l = if strip_tabs { line.trim_start_matches('\t') } else { line.as_str() };
                        if l == delim {
                            break;
                        }
                    }
                }
                segs.push(Segment::default());
            }
            ';' | '(' | ')' => {
                lx.i += 1;
                segs.push(Segment::default());
            }
            '|' => {
                lx.i += 1;
                if lx.peek() == Some('|') || lx.peek() == Some('&') {
                    lx.i += 1;
                }
                segs.push(Segment::default());
            }
            '&' => {
                if lx.at(1) == Some('>') {
                    lx.i += 2;
                    if lx.peek() == Some('>') {
                        lx.i += 1;
                    }
                    if let Some(w) = lx.word() {
                        segs.last_mut().unwrap().redirects.push(w);
                    }
                } else {
                    lx.i += 1;
                    if lx.peek() == Some('&') {
                        lx.i += 1;
                    }
                    segs.push(Segment::default());
                }
            }
            '>' => {
                lx.i += 1;
                // a lone digit word before `>` was a file descriptor, not an argument
                if let Some(last) = segs.last_mut().unwrap().words.last() {
                    if !last.text.is_empty() && last.text.chars().all(|d| d.is_ascii_digit()) && lx.i >= 2 && !matches!(chars[lx.i - 2], ' ' | '\t') {
                        segs.last_mut().unwrap().words.pop();
                    }
                }
                if lx.peek() == Some('>') || lx.peek() == Some('|') {
                    lx.i += 1;
                }
                if lx.peek() == Some('&') {
                    lx.i += 1; // fd duplication (2>&1, >&2): no file
                    let _ = lx.word();
                } else if let Some(w) = lx.word() {
                    segs.last_mut().unwrap().redirects.push(w);
                }
            }
            '<' => {
                if lx.at(1) == Some('<') && lx.at(2) == Some('<') {
                    lx.i += 3;
                    let _ = lx.word();
                } else if lx.at(1) == Some('<') {
                    lx.i += 2;
                    let strip = lx.peek() == Some('-');
                    if strip {
                        lx.i += 1;
                    }
                    if let Some(d) = lx.word() {
                        pending_heredocs.push((d.text, strip));
                    }
                } else {
                    lx.i += 1;
                    let _ = lx.word();
                }
            }
            '#' if segs.last().unwrap().words.is_empty() || matches!(chars.get(lx.i.wrapping_sub(1)), Some(' ' | '\t' | '\n')) => {
                while lx.peek().is_some_and(|c| c != '\n') {
                    lx.i += 1;
                }
            }
            _ => match lx.word() {
                Some(w) => segs.last_mut().unwrap().words.push(w),
                None => lx.i += 1,
            },
        }
    }
    segs
}

const PREFIXES: &[&str] = &["sudo", "command", "env", "time", "nohup", "exec", "builtin", "nice", "stdbuf"];

fn is_assignment(w: &Word) -> bool {
    match w.text.split_once('=') {
        Some((n, _)) => !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !n.starts_with(|c: char| c.is_ascii_digit()),
        None => false,
    }
}

/// Positional (non-option) arguments. After `--` everything is positional.
fn positional(args: &[Word]) -> Vec<&Word> {
    let mut out = Vec::new();
    let mut rest = false;
    for a in args {
        if rest || !a.text.starts_with('-') || a.text == "-" {
            out.push(a);
        } else if a.text == "--" {
            rest = true;
        }
    }
    out
}

fn normalize(path: &str) -> String {
    let abs = path.starts_with('/');
    let mut out: Vec<&str> = Vec::new();
    for c in path.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                if out.last().is_some_and(|l| *l != "..") {
                    out.pop();
                } else if !abs {
                    out.push("..");
                }
            }
            c => out.push(c),
        }
    }
    format!("{}{}", if abs { "/" } else { "" }, out.join("/"))
}

pub fn targets(cmd: &str) -> Targets {
    let mut t = Targets::default();
    // directory the following commands run in: Some("") = worktree root, Some(dir) = a literal directory, None = unknown
    let mut cwd: Option<String> = Some(String::new());
    let subshell = cmd.contains('(') || cmd.contains('{');
    for seg in lex(cmd) {
        let cwd_now = cwd.clone();
        let add = |t: &mut Targets, w: &Word, kind: &'static str| {
            if w.dynamic || w.text.is_empty() {
                t.unresolved += 1;
            } else if !w.text.starts_with("/dev/") {
                let (target, resolved) = if w.text.starts_with('/') {
                    (normalize(&w.text), true)
                } else {
                    match &cwd_now {
                        Some(d) if d.is_empty() => (normalize(&w.text), true),
                        Some(d) => (normalize(&format!("{d}/{}", w.text)), true),
                        None => (w.text.clone(), false),
                    }
                };
                t.writes.push(Write { target, kind, resolved });
            }
        };
        for r in &seg.redirects {
            add(&mut t, r, "redirect");
        }
        let mut words: &[Word] = &seg.words;
        while let Some(w) = words.first() {
            if is_assignment(w) || PREFIXES.contains(&w.text.as_str()) {
                words = &words[1..];
            } else {
                break;
            }
        }
        let Some(name) = words.first() else { continue };
        let name = name.text.rsplit('/').next().unwrap_or("").to_string();
        let args = &words[1..];
        match name.as_str() {
            "cd" | "pushd" | "popd" => {
                t.changes_dir = true;
                let pos = positional(args);
                cwd = match (name.as_str(), pos.as_slice(), subshell, &cwd) {
                    ("cd", [d], false, Some(cur)) if !d.dynamic && !d.text.is_empty() && d.text != "-" => {
                        Some(if d.text.starts_with('/') || cur.is_empty() { normalize(&d.text) } else { normalize(&format!("{cur}/{}", d.text)) })
                    }
                    _ => None,
                };
            }
            "tee" => {
                for a in positional(args) {
                    add(&mut t, a, "tee");
                }
            }
            "sed" => {
                let in_place = args.iter().any(|a| a.text == "--in-place" || a.text.starts_with("--in-place=") || (a.text.starts_with("-i") && !a.text.starts_with("--")) || (a.text.starts_with('-') && !a.text.starts_with("--") && a.text.contains('i') && a.text.chars().skip(1).all(|c| c.is_ascii_alphabetic())));
                if in_place {
                    let script_given = args.iter().any(|a| a.text == "-e" || a.text == "-f" || a.text.starts_with("--expression") || a.text.starts_with("--file"));
                    // `-e SCRIPT` / `-f FILE` consume the following word
                    let mut pos = Vec::new();
                    let mut skip = false;
                    let mut rest = false;
                    let mut empty_suffix = false;
                    for a in args {
                        if skip {
                            skip = false;
                        } else if empty_suffix && a.text.is_empty() {
                            empty_suffix = false; // macOS `-i ''`: an empty backup suffix, not a file
                        } else if rest || !a.text.starts_with('-') {
                            pos.push(a);
                        } else if a.text == "--" {
                            rest = true;
                        } else if a.text == "-e" || a.text == "-f" {
                            skip = true;
                        } else if a.text == "-i" {
                            empty_suffix = true;
                        }
                    }
                    let files = if script_given { &pos[..] } else { pos.get(1..).unwrap_or(&[]) };
                    for f in files {
                        add(&mut t, f, "in_place_edit");
                    }
                }
            }
            "perl" | "ruby" => {
                let in_place = args.iter().any(|a| a.text.starts_with('-') && !a.text.starts_with("--") && a.text.contains('i'));
                if in_place {
                    let mut pos = Vec::new();
                    let mut skip = false;
                    for a in args {
                        if skip {
                            skip = false;
                        } else if a.text.starts_with('-') {
                            if a.text.ends_with('e') && a.text.len() <= 4 {
                                skip = true;
                            }
                        } else {
                            pos.push(a);
                        }
                    }
                    for f in pos {
                        add(&mut t, f, "in_place_edit");
                    }
                }
            }
            "mv" | "cp" | "install" => {
                let pos = positional(args);
                if pos.len() >= 2 {
                    let (dest, srcs) = pos.split_last().unwrap();
                    let dkind = if name == "mv" { "move_destination" } else { "copy_destination" };
                    add(&mut t, dest, dkind);
                    for s in srcs {
                        if !dest.dynamic && !s.dynamic {
                            let base = s.text.trim_end_matches('/').rsplit('/').next().unwrap_or("");
                            // the destination may be a directory: the file would land inside it
                            let joined = format!("{}/{}", dest.text.trim_end_matches('/'), base);
                            add(&mut t, &Word { text: joined, dynamic: false }, dkind);
                        }
                        if name == "mv" {
                            add(&mut t, s, "move_source");
                        }
                    }
                }
            }
            "rm" | "unlink" => {
                for a in positional(args) {
                    add(&mut t, a, "remove");
                }
            }
            "touch" => {
                for a in positional(args) {
                    add(&mut t, a, "touch");
                }
            }
            "truncate" => {
                let mut skip = false;
                for a in args {
                    if skip {
                        skip = false;
                    } else if a.text == "-s" || a.text == "-r" {
                        skip = true;
                    } else if !a.text.starts_with('-') {
                        add(&mut t, a, "truncate");
                    }
                }
            }
            "dd" => {
                for a in args {
                    if let Some(f) = a.text.strip_prefix("of=") {
                        add(&mut t, &Word { text: f.to_string(), dynamic: a.dynamic }, "dd_output");
                    }
                }
            }
            "git" => {
                let sub = args.iter().position(|a| !a.text.starts_with('-'));
                if let Some(i) = sub {
                    let verb = args[i].text.as_str();
                    if verb == "checkout" || verb == "restore" {
                        // only paths after `--` (checkout) or any positional (restore) are file targets
                        let rest = &args[i + 1..];
                        let paths: Vec<&Word> = if verb == "checkout" {
                            rest.iter().skip_while(|a| a.text != "--").skip(1).collect()
                        } else {
                            positional(rest)
                        };
                        for p in paths {
                            add(&mut t, p, "restore");
                        }
                    }
                }
            }
            _ => {}
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(cmd: &str) -> Vec<(String, &'static str)> {
        targets(cmd).writes.into_iter().map(|w| (w.target, w.kind)).collect()
    }

    #[test]
    fn redirects_and_heredocs() {
        assert_eq!(kinds("echo hi > a.txt"), vec![("a.txt".into(), "redirect")]);
        assert_eq!(kinds("echo hi >> 'my file.txt'"), vec![("my file.txt".into(), "redirect")]);
        assert_eq!(kinds("cat > src/x.rs <<'EOF'\nfn main() {}\nEOF\nls"), vec![("src/x.rs".into(), "redirect")]);
        // text inside a heredoc body is not a command
        assert!(kinds("cat <<EOF\necho x > not_a_target\nEOF").is_empty());
        assert_eq!(kinds("cmd 2>&1 | tee -a out.log"), vec![("out.log".into(), "tee")]);
        assert!(kinds("cmd > /dev/null 2>&1").is_empty());
        assert_eq!(kinds("cmd &> all.log"), vec![("all.log".into(), "redirect")]);
    }

    #[test]
    fn in_place_edits_and_file_operations() {
        assert_eq!(kinds("sed -i '' 's/a/b/' f.py"), vec![("f.py".into(), "in_place_edit")]);
        assert_eq!(kinds("sed -i.bak -e 's/a/b/' -e 's/c/d/' x y"), vec![("x".into(), "in_place_edit"), ("y".into(), "in_place_edit")]);
        assert!(kinds("sed -n 's/a/b/p' f.py").is_empty(), "not in place");
        assert_eq!(kinds("perl -pi -e 's/a/b/' f.pl"), vec![("f.pl".into(), "in_place_edit")]);
        assert_eq!(kinds("rm -rf build old.txt"), vec![("build".into(), "remove"), ("old.txt".into(), "remove")]);
        assert_eq!(kinds("touch a b"), vec![("a".into(), "touch"), ("b".into(), "touch")]);
        let mv = kinds("mv a.txt b.txt");
        assert!(mv.contains(&("b.txt".into(), "move_destination")) && mv.contains(&("a.txt".into(), "move_source")));
        let cp = kinds("cp src.txt dir/");
        assert!(cp.contains(&("dir/src.txt".into(), "copy_destination")));
        assert_eq!(kinds("dd if=/dev/zero of=img bs=1"), vec![("img".into(), "dd_output")]);
        assert_eq!(kinds("git checkout -- a.rs b.rs"), vec![("a.rs".into(), "restore"), ("b.rs".into(), "restore")]);
        assert_eq!(kinds("git restore --staged f"), vec![("f".into(), "restore")]);
        assert_eq!(kinds("sudo env FOO=1 tee x"), vec![("x".into(), "tee")]);
    }

    #[test]
    fn reads_and_unknowns_are_not_writes() {
        for c in ["cat a.txt", "git diff a.txt", "grep -n x a.txt", "ls -la", "git status", "git checkout main", "echo a # > b", "sed -n 1p a"] {
            assert!(kinds(c).is_empty(), "{c}: {:?}", kinds(c));
        }
        let t = targets("echo x > $OUT && cp a $DEST && rm *.o && echo y > ~/f");
        assert!(t.writes.is_empty(), "{:?}", t.writes);
        assert_eq!(t.unresolved, 4);
        assert!(targets("cd sub && echo x > f").changes_dir);
        // literal cd is tracked; unknown cd makes later relative targets unmatchable
        assert_eq!(kinds("cd sub && echo x > f"), vec![("sub/f".into(), "redirect")]);
        assert_eq!(kinds("cd a/b && cd ../c && touch f"), vec![("a/c/f".into(), "touch")]);
        assert_eq!(kinds("cd /abs/dir && touch ./f"), vec![("/abs/dir/f".into(), "touch")]);
        let t = targets("cd $X && echo x > f && echo y > /abs/g");
        assert_eq!(t.writes.iter().map(|w| (w.target.as_str(), w.resolved)).collect::<Vec<_>>(), vec![("f", false), ("/abs/g", true)]);
        assert!(!targets("(cd x; echo 1 > y)").writes[0].resolved, "subshell scoping is not modelled");
    }

    #[test]
    fn multiple_commands_and_quotes() {
        assert_eq!(kinds("a && echo 1 > one; echo 2 > \"two words\" || true"), vec![("one".into(), "redirect"), ("two words".into(), "redirect")]);
        assert_eq!(kinds("echo \"a > b\" > real"), vec![("real".into(), "redirect")]);
        assert_eq!(kinds("(cd x; echo 1 > y)"), vec![("y".into(), "redirect")]);
    }
}
