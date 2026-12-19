use clap::{Parser, Subcommand};
use std::path::PathBuf;
use wai::ingest::{self, Provider};
use wai::{git, storage, Result};

#[derive(Parser)]
#[command(name = "wai", version, about = "See why the code changed")]
struct Cli {
    /// Run as if started in this directory
    #[arg(short = 'C', global = true)]
    dir: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Register the current Git checkout (requires --yes; never implicit)
    Register {
        #[arg(long)]
        yes: bool,
    },
    /// List registered checkouts
    Status,
    /// Import existing local agent history for registered checkouts (idempotent, incremental)
    Import {
        /// codex | claude (default: both)
        #[arg(long)]
        provider: Option<String>,
        /// import this file instead of discovering history
        #[arg(long)]
        file: Option<PathBuf>,
    },
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let cwd = match cli.dir {
        Some(d) => d,
        None => std::env::current_dir()?,
    };
    match cli.cmd {
        Cmd::Register { yes } => {
            let loc = git::locate(&cwd)?;
            let mut store = storage::Store::open(&storage::data_root()?)?;
            let r = store.register(&loc, yes)?;
            println!(
                "{} {}\nproject {}\nworktree {}",
                if r.newly_registered { "registered" } else { "already registered" },
                loc.toplevel.display(), r.project_id, r.worktree_id
            );
        }
        Cmd::Status => {
            let store = storage::Store::open(&storage::data_root()?)?;
            for (wid, pid, top) in store.list_worktrees()? {
                println!("{wid}\t{pid}\t{}", String::from_utf8_lossy(&top));
            }
        }
        Cmd::Import { provider, file } => {
            let mut store = storage::Store::open(&storage::data_root()?)?;
            let providers: Vec<Provider> = match provider.as_deref() {
                None => vec![Provider::Codex, Provider::Claude],
                Some("codex") => vec![Provider::Codex],
                Some("claude") => vec![Provider::Claude],
                Some(o) => return Err(wai::Error::Invalid(format!("unknown provider {o}"))),
            };
            let (mut files, mut records, mut events, mut unscoped) = (0u64, 0u64, 0usize, 0u64);
            for p in providers {
                let paths = match &file {
                    Some(f) => vec![f.clone()],
                    None => ingest::discover(p),
                };
                for path in paths {
                    let r = ingest::import_file(&mut store, p, &path)?;
                    files += 1;
                    records += r.records_new;
                    events += r.events_new;
                    unscoped += r.stalled_unauthorized_at.is_some() as u64;
                    for d in r.diagnostics.iter().filter(|d| d.kind != "unauthorized_scope") {
                        eprintln!("{}:{}: {} {}", path.display(), d.ordinal, d.kind, d.detail);
                    }
                }
            }
            println!("files {files}, new records {records}, new events {events}, outside registered checkouts (metadata only) {unscoped}");
        }
    }
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("wai: {e}");
        std::process::exit(1);
    }
}
