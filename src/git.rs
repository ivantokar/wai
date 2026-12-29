//! Allowlisted, hardened Git subprocess interface (research/m0.2/git-safety-probe.md).
use crate::{Error, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Run an allowlisted read-only Git command in `cwd`.
pub fn run(cwd: &Path, args: &[&str]) -> Result<Vec<u8>> {
    const ALLOWED: &[&str] = &["rev-parse", "diff", "status", "ls-files", "cat-file", "log", "show"];
    let sub = args.first().copied().unwrap_or("");
    if !ALLOWED.contains(&sub) {
        return Err(Error::Git(format!("subcommand not allowlisted: {sub}")));
    }
    let mut cmd = Command::new("git");
    for f in filter_overrides(cwd)? {
        cmd.args(["-c", &f]);
    }
    cmd.current_dir(cwd)
        .args([
            "--no-optional-locks", "--no-pager",
            "-c", "core.fsmonitor=false", "-c", "core.pager=cat",
            "-c", "core.hooksPath=/dev/null", "-c", "diff.external=",
            "-c", "core.untrackedCache=false", "-c", "protocol.allow=never",
        ])
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0");
    let out = cmd.output()?;
    if !out.status.success() {
        return Err(Error::Git(String::from_utf8_lossy(&out.stderr).trim().to_string()));
    }
    Ok(out.stdout)
}

/// Clean/smudge/process filters are executable helpers that Git runs while hashing worktree files
/// (even for `status`/`diff`), and `--no-ext-diff --no-textconv` do not stop them. Neutralize every
/// configured filter by name. Listing configuration executes nothing.
fn filter_overrides(cwd: &Path) -> Result<Vec<String>> {
    let out = Command::new("git")
        .current_dir(cwd)
        .args(["--no-optional-locks", "config", "--local", "--null", "--get-regexp", r"^filter\..*\.(clean|smudge|process|required)$"])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()?;
    let mut names = std::collections::BTreeSet::new();
    for entry in out.stdout.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        let key = entry.split(|b| *b == b'\n').next().unwrap_or(&[]);
        let key = String::from_utf8_lossy(key);
        if let Some(rest) = key.strip_prefix("filter.") {
            if let Some((name, _)) = rest.rsplit_once('.') {
                names.insert(name.to_string());
            }
        }
    }
    let mut args = Vec::new();
    for n in names {
        for var in ["clean", "smudge", "process"] {
            args.push(format!("filter.{n}.{var}="));
        }
        args.push(format!("filter.{n}.required=false"));
    }
    Ok(args)
}

/// Identity of a checkout: its top level and shared common dir (absolute, canonical).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoLocation {
    pub toplevel: PathBuf,
    pub git_dir: PathBuf,
    pub common_dir: PathBuf,
}

pub fn locate(cwd: &Path) -> Result<RepoLocation> {
    let out = run(cwd, &["rev-parse", "--show-toplevel", "--absolute-git-dir", "--git-common-dir"])?;
    let text = String::from_utf8_lossy(&out);
    let mut lines = text.lines();
    let mut next = || lines.next().ok_or_else(|| Error::Git("unexpected rev-parse output".into()));
    let toplevel = PathBuf::from(next()?);
    let git_dir = PathBuf::from(next()?);
    let common = PathBuf::from(next()?);
    let common_dir = if common.is_absolute() { common } else { cwd.join(common) };
    Ok(RepoLocation {
        toplevel: std::fs::canonicalize(toplevel)?,
        git_dir: std::fs::canonicalize(git_dir)?,
        common_dir: std::fs::canonicalize(common_dir)?,
    })
}

/// Result of a bounded folder scan for Git checkouts. Discovery never registers anything.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Discovery {
    pub candidates: Vec<PathBuf>,
    /// the scan hit its directory budget and may have missed candidates
    pub truncated: bool,
}

pub const DISCOVERY_MAX_DIRS: usize = 2000;
const SKIP_DIRS: &[&str] = &["node_modules", "target", "vendor", "Pods", "build", "dist"];

/// Find checkouts (directories containing `.git`) below `root`, at most `depth` levels deep and
/// `DISCOVERY_MAX_DIRS` directories visited. Does not follow symlinks or descend into checkouts.
pub fn discover(root: &Path, depth: usize) -> Result<Discovery> {
    let mut out = Discovery::default();
    let mut visited = 0usize;
    let mut stack = vec![(std::fs::canonicalize(root)?, 0usize)];
    while let Some((dir, d)) = stack.pop() {
        visited += 1;
        if visited > DISCOVERY_MAX_DIRS {
            out.truncated = true;
            break;
        }
        if dir.join(".git").exists() {
            out.candidates.push(dir);
            continue;
        }
        if d >= depth {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut subs: Vec<PathBuf> = rd
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.path())
            .filter(|p| p.file_name().is_some_and(|n| !n.to_string_lossy().starts_with('.') && !SKIP_DIRS.contains(&n.to_string_lossy().as_ref())))
            .collect();
        subs.sort();
        subs.reverse();
        stack.extend(subs.into_iter().map(|p| (p, d + 1)));
    }
    out.candidates.sort();
    Ok(out)
}

#[derive(Debug, Clone)]
pub struct Commit {
    pub sha: String,
    pub author: String,
    pub date: String,
    pub subject: String,
}

/// Latest commits of the current branch (bounded). A repository without commits has an empty history.
pub fn log(top: &Path, limit: usize) -> Result<Vec<Commit>> {
    let n = format!("-n{}", limit.min(1000));
    let Ok(out) = run(top, &["log", &n, "--no-color", "--format=%H%x1f%an%x1f%aI%x1f%s"]) else { return Ok(Vec::new()) };
    Ok(String::from_utf8_lossy(&out)
        .lines()
        .filter_map(|l| {
            let mut p = l.split('\u{1f}');
            Some(Commit { sha: p.next()?.to_string(), author: p.next()?.to_string(), date: p.next()?.to_string(), subject: p.next()?.to_string() })
        })
        .collect())
}
