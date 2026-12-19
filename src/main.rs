use clap::{Parser, Subcommand};
use std::path::PathBuf;
use wai::ingest::{self, Provider};
use wai::{git, provenance, render, storage, Result};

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
enum GroupCmd {
    Create { name: String },
    /// Delete the group only; repositories and history are kept
    Delete { name: String },
    /// Add the (already registered) checkout in -C/cwd to the group
    Add { name: String },
    Remove { name: String },
    List,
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
    /// Show current Git changes with the strongest supported evidence-qualified claims
    Changes {
        /// machine-readable output
        #[arg(long)]
        json: bool,
        /// inspect every registered member of this group (independent comparisons, labeled)
        #[arg(long)]
        group: Option<String>,
    },
    /// Manage logical project groups (never register or delete repositories)
    Group {
        #[command(subcommand)]
        cmd: GroupCmd,
    },
    /// Interactive view of changes and their evidence
    Tui,
    /// Show the recorded sessions (prompts and edit actions) for the current checkout
    Sessions,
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

/// Resolve the registered worktree for `cwd`; never registers implicitly.
fn open_scope(cwd: &std::path::Path) -> Result<(storage::Store, String, PathBuf)> {
    let loc = git::locate(cwd)?;
    let mut store = storage::Store::open(&storage::data_root()?)?;
    let reg = store.register(&loc, false).map_err(|_| wai::Error::Invalid(format!("{} is not registered; run `wai register --yes`", loc.toplevel.display())))?;
    Ok((store, reg.worktree_id, loc.toplevel))
}

/// Project id of an already registered checkout; never registers.
fn project_of(store: &mut storage::Store, cwd: &std::path::Path) -> Result<String> {
    let loc = git::locate(cwd)?;
    store
        .register(&loc, false)
        .map(|r| r.project_id)
        .map_err(|_| wai::Error::Invalid(format!("{} is not registered; run `wai register --yes`", loc.toplevel.display())))
}

fn run_tui(mut app: wai::tui::App) -> Result<()> {
    use crossterm::event::{self, Event, KeyCode};
    use wai::tui::Key;
    let mut term = ratatui::init();
    let res = loop {
        if let Err(e) = term.draw(|f| app.draw(f)) {
            break Err(wai::Error::Io(e));
        }
        match event::read() {
            Ok(Event::Key(k)) if k.kind == event::KeyEventKind::Press => {
                let key = match k.code {
                    KeyCode::Char('q') | KeyCode::Esc => Key::Quit,
                    KeyCode::Char('j') | KeyCode::Down => Key::Down,
                    KeyCode::Char('k') | KeyCode::Up => Key::Up,
                    KeyCode::Char('?') => Key::Help,
                    _ => Key::Other,
                };
                if app.handle(key) {
                    break Ok(());
                }
            }
            Ok(_) => {}
            Err(e) => break Err(wai::Error::Io(e)),
        }
    };
    ratatui::restore();
    res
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
        Cmd::Group { cmd } => {
            let mut store = storage::Store::open(&storage::data_root()?)?;
            match cmd {
                GroupCmd::Create { name } => {
                    store.create_group(&name)?;
                    println!("created group {name}");
                }
                GroupCmd::Delete { name } => {
                    store.delete_group(&name)?;
                    println!("deleted group {name} (repositories and history kept)");
                }
                GroupCmd::Add { name } => {
                    let pid = project_of(&mut store, &cwd)?;
                    println!("{}", if store.add_to_group(&name, &pid)? { "added" } else { "already a member" });
                }
                GroupCmd::Remove { name } => {
                    let pid = project_of(&mut store, &cwd)?;
                    println!("{}", if store.remove_from_group(&name, &pid)? { "removed" } else { "was not a member" });
                }
                GroupCmd::List => {
                    for (n, members) in store.groups()? {
                        println!("{n}: {} member(s)", members.len());
                    }
                }
            }
        }
        Cmd::Changes { json, group: Some(g) } => {
            let store = storage::Store::open(&storage::data_root()?)?;
            let mut all = Vec::new();
            for (_, wt, top) in store.group_worktrees(&g)? {
                let c = provenance::inspect(&store, &wt, &top)?;
                all.push((top, c));
            }
            if json {
                let v: Vec<_> = all.iter().map(|(t, c)| serde_json::json!({"worktree": t.to_string_lossy(), "comparison": c})).collect();
                println!("{}", serde_json::to_string_pretty(&v).map_err(|e| wai::Error::Invalid(e.to_string()))?);
            } else {
                for (top, c) in &all {
                    println!("== {} ==", render::safe(&top.to_string_lossy()));
                    print!("{}", render::changes(c));
                }
            }
        }
        Cmd::Changes { json, group: None } => {
            let (store, wt, top) = open_scope(&cwd)?;
            let c = provenance::inspect(&store, &wt, &top)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&c).map_err(|e| wai::Error::Invalid(e.to_string()))?);
            } else {
                print!("{}", render::changes(&c));
            }
        }
        Cmd::Tui => {
            let (store, wt, top) = open_scope(&cwd)?;
            let cmp = provenance::inspect(&store, &wt, &top)?;
            run_tui(wai::tui::App::new(cmp))?;
        }
        Cmd::Sessions => {
            let (store, wt, _) = open_scope(&cwd)?;
            print!("{}", render::sessions(&store.events_detailed(&wt)?));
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
