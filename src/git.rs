//! Allowlisted, hardened Git subprocess interface (research/m0.2/git-safety-probe.md).
use crate::{Error, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Run an allowlisted read-only Git command in `cwd`.
pub fn run(cwd: &Path, args: &[&str]) -> Result<Vec<u8>> {
    const ALLOWED: &[&str] = &["rev-parse", "diff", "status", "ls-files", "cat-file"];
    let sub = args.first().copied().unwrap_or("");
    if !ALLOWED.contains(&sub) {
        return Err(Error::Git(format!("subcommand not allowlisted: {sub}")));
    }
    let mut cmd = Command::new("git");
    cmd.current_dir(cwd)
        .args([
            "--no-optional-locks", "--no-pager",
            "-c", "core.fsmonitor=false", "-c", "core.pager=cat",
            "-c", "core.hooksPath=/dev/null", "-c", "diff.external=",
            "-c", "core.untrackedCache=false", "-c", "protocol.allow=never",
        ])
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0");
    let out = cmd.output()?;
    if !out.status.success() {
        return Err(Error::Git(String::from_utf8_lossy(&out.stderr).trim().to_string()));
    }
    Ok(out.stdout)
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
