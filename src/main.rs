use clap::{Parser, Subcommand};
use std::path::PathBuf;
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
    }
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("wai: {e}");
        std::process::exit(1);
    }
}
