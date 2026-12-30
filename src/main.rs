use clap::{Parser, Subcommand};
use std::path::PathBuf;
use wai::ingest::{self, Provider};
use wai::{git, graph, provenance, render, search, storage, ui::Ui, Result};

#[derive(Parser)]
#[command(
    name = "wai",
    version,
    about = "See why the code changed",
    after_help = "Run `wai` with no command inside a Git checkout to open the interactive view.\nOn first run it guides you through setup (the same as `wai init`); nothing is collected before you agree.\nScripting: `wai init --yes`, then `wai changes`, `wai search WORDS`, `wai status`."
)]
struct Cli {
    /// Run as if started in this directory
    #[arg(short = 'C', global = true)]
    dir: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum GroupCmd {
    Create { name: String },
    /// Delete the group only; repositories and history are kept
    Delete { name: String },
    /// Add checkouts (default: the one in -C/cwd) to the group. Unregistered ones are rejected
    /// unless --register --yes is given: group membership never registers anything implicitly.
    Add {
        name: String,
        paths: Vec<PathBuf>,
        #[arg(long)]
        register: bool,
        #[arg(long)]
        yes: bool,
    },
    Remove { name: String },
    List,
}

#[derive(Subcommand)]
enum HooksCmd {
    Install {
        /// codex | claude
        provider: String,
        /// hook configuration file (default: the provider's user-level file)
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        yes: bool,
    },
    Uninstall {
        provider: String,
        #[arg(long)]
        config: Option<PathBuf>,
    },
}

fn default_hook_config(provider: &str) -> Result<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME").ok_or_else(|| wai::Error::Invalid("HOME is not set".into()))?);
    match provider {
        "claude" => Ok(std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| home.join(".claude")).join("settings.json")),
        "codex" => Ok(std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".codex")).join("hooks.json")),
        o => Err(wai::Error::Invalid(format!("unknown provider {o}"))),
    }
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
    /// Search retained evidence (prompts, agent statements, commands, paths, patches) with SQLite FTS5.
    /// Scope is the current registered checkout, or `--group`. Matching is lexical: an empty result
    /// means no match in retained evidence, not that something never happened.
    Search {
        /// terms (all must match); "quoted text" matches a phrase. Never raw FTS syntax
        query: Vec<String>,
        #[arg(long)]
        group: Option<String>,
        #[arg(long)]
        provider: Option<String>,
        #[arg(long)]
        session: Option<String>,
        /// repository-relative file or directory
        #[arg(long)]
        file: Option<String>,
        /// prompt | agent | command | path | patch
        #[arg(long)]
        kind: Option<String>,
        /// YYYY-MM-DD or UTC timestamp (events without a known time are excluded and counted)
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        to: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long, default_value_t = 0)]
        offset: usize,
        /// rebuild the index of the searched checkouts from retained events first
        #[arg(long)]
        reindex: bool,
        #[arg(long)]
        json: bool,
        /// open the interactive search screen with this query (current checkout only)
        #[arg(long)]
        tui: bool,
    },
    /// Explore the evidence around a change or a recorded event as a bounded relation tree.
    /// Start from a file (`--file`, optionally `--hunk N`, 1-based) or an event (`--event KEY`, a
    /// prefix of at least 8 characters as printed by `wai search`). Edges keep their own status;
    /// traversal never upgrades inferred evidence, and no verification or causal link is invented.
    Graph {
        #[arg(long, conflicts_with = "event")]
        file: Option<String>,
        #[arg(long, requires = "file")]
        hunk: Option<usize>,
        #[arg(long)]
        event: Option<String>,
        #[arg(long, default_value_t = 2)]
        depth: usize,
        #[arg(long)]
        json: bool,
        /// run the same query in every member of a group; each checkout gets its own labeled graph and
        /// no edge is ever drawn between repositories
        #[arg(long)]
        group: Option<String>,
    },
    /// Manage logical project groups (never register or delete repositories)
    Group {
        #[command(subcommand)]
        cmd: GroupCmd,
    },
    /// Stop all new collection for this checkout (history import and live capture) without deleting anything
    Pause,
    /// Resume collection for this checkout
    Resume,
    /// Turn historical import on or off for this checkout (independent of live capture)
    History {
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// Delete everything collected for this checkout and disable collection until re-enabled (keeps registration)
    Clear {
        #[arg(long)]
        yes: bool,
    },
    /// Unregister this checkout and delete everything collected for it
    Remove {
        #[arg(long)]
        yes: bool,
    },
    /// List Git checkouts below a folder (bounded scan); registers nothing
    Discover {
        path: PathBuf,
        #[arg(long, default_value_t = 2)]
        depth: usize,
    },
    /// Hook entry point (called by the agent): stores a bounded record, always answers neutrally
    Capture {
        #[arg(long)]
        provider: String,
    },
    /// Install or remove Wai's hook entries in an agent's hook configuration (explicit, reversible)
    Hooks {
        #[command(subcommand)]
        cmd: HooksCmd,
    },
    /// Enable or disable live capture for the current checkout (independent of history import)
    Live {
        #[arg(long)]
        off: bool,
    },
    /// Interactive view of changes and their evidence
    /// Guided setup for this checkout: register, import history, optionally enable live capture (also what a bare `wai` offers on first run)
    Init {
        /// Non-interactive: register and import history, without prompts and without touching agent configuration
        #[arg(long)]
        yes: bool,
    },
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

/// Time window for graph events: only for a working-tree comparison of tracked files (a commit's graph
/// needs that commit's own window, so it loads everything).
fn graph_window(top: &std::path::Path, cmp: &provenance::Comparison) -> Option<i64> {
    if cmp.files.iter().any(|f| matches!(f.side, provenance::Side::Committed | provenance::Side::Untracked)) {
        return None;
    }
    provenance::baseline_since_paths(top, &cmp.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>())
}

/// Sessions the terminal view keeps in memory (the most recently active); `wai sessions` lists all.
const TUI_SESSIONS: usize = 200;

/// Graph closure for the TUI: explores the comparison on screen (working tree or a commit) with fresh events.
fn tui_grapher(store: storage::Store, wt: String, top: PathBuf) -> wai::tui::Grapher {
    Box::new(move |cmp, root| {
        let events = store.events_compact(&wt, graph_window(top.as_path(), cmp), None).map_err(|e| e.to_string())?;
        graph::explore(&events, cmp, &top, root, 2).map_err(|e| e.to_string())
    })
}

/// Search closure for the TUI: indexes pending events of this checkout, then runs one query.
fn tui_searcher(mut store: storage::Store, wt: String) -> wai::tui::Searcher {
    Box::new(move |text| {
        let ids = vec![wt.clone()];
        store.index_pending(&ids).map_err(|e| e.to_string())?;
        store.search(&ids, &search::Query { text: text.to_string(), limit: 50, ..Default::default() }).map_err(|e| e.to_string())
    })
}

fn run_tui(mut app: wai::tui::App) -> Result<()> {
    use crossterm::event::{self, Event, KeyCode};
    use wai::tui::Key;
    let mut term = ratatui::init();
    let res = loop {
        if let Err(e) = term.draw(|f| app.draw(f)) {
            break Err(wai::Error::Io(e));
        }
        match event::poll(std::time::Duration::from_secs(5)) {
            Ok(false) => {
                app.tick();
                continue;
            }
            Err(e) => break Err(wai::Error::Io(e)),
            Ok(true) => {}
        }
        match event::read() {
            Ok(Event::Key(k)) if k.kind == event::KeyEventKind::Press => {
                let ctrl = k.modifiers.contains(event::KeyModifiers::CONTROL);
                let key = match k.code {
                    KeyCode::Char('f') if ctrl => Key::Search,
                    KeyCode::Char('g') if ctrl => Key::Graph,
                    KeyCode::Char('c') if ctrl => Key::Quit,
                    KeyCode::Char(c) if !ctrl => Key::Char(c),
                    KeyCode::Esc => Key::Esc,
                    KeyCode::Char('d') if ctrl => Key::PageDown,
                    KeyCode::Char('u') if ctrl => Key::PageUp,
                    KeyCode::PageDown => Key::PageDown,
                    KeyCode::PageUp => Key::PageUp,
                    KeyCode::Tab => Key::Tab,
                    KeyCode::BackTab => Key::BackTab,
                    KeyCode::Enter => Key::Enter,
                    KeyCode::Backspace => Key::Backspace,
                    KeyCode::Down => Key::Down,
                    KeyCode::Up => Key::Up,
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


struct ImportTotals {
    drained: usize,
    files: u64,
    records: u64,
    events: usize,
    unscoped: u64,
    diagnostics: Vec<String>,
}

/// Drain captured hook records, then import agent history incrementally. Authorization (registration,
/// pause, history on/off) is enforced by the store. Silent: callers decide what to print.
fn import_all(provider: Option<&str>, file: Option<&std::path::Path>) -> Result<ImportTotals> {
    let mut store = storage::Store::open(&storage::data_root()?)?;
    let mut t = ImportTotals { drained: wai::capture::drain(&mut store, 10_000)?, files: 0, records: 0, events: 0, unscoped: 0, diagnostics: Vec::new() };
    let providers: Vec<Provider> = match provider {
        None => vec![Provider::Codex, Provider::Claude],
        Some("codex") => vec![Provider::Codex],
        Some("claude") => vec![Provider::Claude],
        Some(o) => return Err(wai::Error::Invalid(format!("unknown provider {o}"))),
    };
    for p in providers {
        let paths = match file {
            Some(f) => vec![f.to_path_buf()],
            None => ingest::discover(p),
        };
        for path in paths {
            let r = ingest::import_file(&mut store, p, &path)?;
            t.files += 1;
            t.records += r.records_new;
            t.events += r.events_new;
            t.unscoped += r.stalled_unauthorized_at.is_some() as u64;
            for d in r.diagnostics.iter().filter(|d| d.kind != "unauthorized_scope") {
                t.diagnostics.push(format!("{}:{}: {} {}", path.display(), d.ordinal, d.kind, d.detail));
            }
        }
    }
    Ok(t)
}

fn run_import(provider: Option<&str>, file: Option<&std::path::Path>) -> Result<()> {
    let t = import_all(provider, file)?;
    if t.drained > 0 {
        println!("drained {} captured hook record(s)", t.drained);
    }
    for d in &t.diagnostics {
        eprintln!("{d}");
    }
    let u = Ui::stdout();
    if u.color {
        println!("{}", u.ok(&format!("Imported {} new event(s) from {} file(s)", t.events, t.files)));
        println!("{}", u.dim(&format!("  {} new record(s); {} file(s) belong to checkouts you have not registered (metadata only)", t.records, t.unscoped)));
    } else {
        println!("files {}, new records {}, new events {}, outside registered checkouts (metadata only) {}", t.files, t.records, t.events, t.unscoped);
    }
    Ok(())
}

/// One line about what is being collected for this checkout, for the TUI.
fn collection_status(store: &storage::Store, top: &std::path::Path) -> String {
    let Ok(all) = store.scope_status() else { return String::new() };
    let Some(sc) = all.iter().find(|sc| sc.toplevel == top) else { return String::new() };
    if sc.paused {
        return format!("collection paused · {} events ", sc.events);
    }
    format!("history {} · live {} · {} events{} ", if sc.history { "on" } else { "off" }, if sc.live { "on" } else { "off" }, sc.events, if sc.pending > 0 { format!(" · {} pending", sc.pending) } else { String::new() })
}

fn open_ui(cwd: &std::path::Path) -> Result<()> {
    // Bring in what agents did since the last run before looking (authorized scopes only).
    let fresh = import_all(None, None).map(|t| t.events + t.drained).unwrap_or(0);
    let (store, wt, top) = open_scope(cwd)?;
    let cmp = provenance::inspect(&store, &wt, &top)?;
    let mut app = wai::tui::App::new(cmp);
    app.set_status(collection_status(&store, &top));
    app.set_grapher(tui_grapher(storage::Store::open(&storage::data_root()?)?, wt.clone(), top.clone()));
    app.set_commits(git::log(&top, 200)?, {
        let (cstore, cwt, ctop) = (storage::Store::open(&storage::data_root()?)?, wt.clone(), top.clone());
        Box::new(move |sha| provenance::inspect_commit(&cstore, &cwt, &ctop, sha).map_err(|e| e.to_string()))
    });
    app.set_turns(render::turns(&store.events_for_sessions(&wt, Some(TUI_SESSIONS))?));
    {
        let (rwt, rtop) = (wt.clone(), top.clone());
        app.set_refresher(Box::new(move |force| {
            let t = import_all(None, None).map_err(|e| e.to_string())?;
            let new_events = t.events + t.drained;
            if new_events == 0 && !force {
                return Ok(None);
            }
            let store = storage::Store::open(&storage::data_root().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            let cmp = provenance::inspect(&store, &rwt, &rtop).map_err(|e| e.to_string())?;
            let turns = render::turns(&store.events_for_sessions(&rwt, Some(TUI_SESSIONS)).map_err(|e| e.to_string())?);
            let commits = git::log(&rtop, 200).map_err(|e| e.to_string())?;
            Ok(Some(wai::tui::Refreshed { cmp, commits, turns, status: collection_status(&store, &rtop), new_events }))
        }));
    }
    app.set_searcher(tui_searcher(store, wt));
    if fresh > 0 {
        app.notify(format!("{fresh} new event(s) collected"));
    }
    run_tui(app)
}

fn ask(question: &str, default_yes: bool) -> Result<bool> {
    use std::io::{BufRead, Write};
    print!("{} ", Ui::stdout().confirm_prompt(question, default_yes));
    std::io::stdout().flush()?;
    let mut line = String::new();
    if std::io::stdin().lock().read_line(&mut line)? == 0 {
        return Ok(false);
    }
    Ok(match line.trim().to_lowercase().as_str() {
        "" => default_yes,
        "y" | "yes" | "т" | "так" => true,
        _ => false,
    })
}

/// Offer live capture for one agent, only when that agent is installed (its config folder exists).
/// Nothing is edited without an explicit yes; Codex additionally requires the user's own trust step.
fn offer_live_capture(u: Ui, provider: &str, label: &str, worktree_id: &str) -> Result<()> {
    let Ok(path) = default_hook_config(provider) else { return Ok(()) };
    if !path.parent().is_some_and(|d| d.exists()) {
        return Ok(());
    }
    println!();
    println!("{}", u.dim(&format!("Live capture records new {label} sessions as they happen. It adds hook entries to {} (undo: `wai hooks uninstall --provider {provider}`).", path.display())));
    if !ask(&format!("Capture new {label} sessions live?"), false)? {
        return Ok(());
    }
    let exe = std::env::current_exe()?.to_string_lossy().into_owned();
    let n = wai::capture::install(&path, &exe, provider)?;
    storage::Store::open(&storage::data_root()?)?.set_live_capture(worktree_id, true)?;
    println!("{}", u.ok(&format!("Added {n} hook entr{} for {label}; live capture is on", if n == 1 { "y" } else { "ies" })));
    if provider == "codex" {
        println!("{}", u.warn("Codex asks you to review and trust new hooks. Start Codex and approve them (/hooks); until then nothing is captured."));
    }
    Ok(())
}

/// Guided setup. Every step needs an explicit yes; `--yes` covers only registration and history import
/// (never agent configuration).
fn run_init(cwd: &std::path::Path, yes: bool) -> Result<()> {
    let u = Ui::stdout();
    let loc = git::locate(cwd)?;
    let mut store = storage::Store::open(&storage::data_root()?)?;
    let top = loc.toplevel.display().to_string();
    let known = store.register(&loc, false).is_ok();
    if !known {
        println!("\n  {}  {}\n", u.logo(), u.dim("See why the code changed"));
        println!("  Wai links Git changes to what coding agents did, using local history only.");
        println!("  Nothing leaves this machine, and nothing is collected before you agree.\n");
        println!("{}", u.kv("checkout", &top));
        println!("\n{}", u.step(1, "Register this checkout"));
        if !(yes || ask("Register it?", false)?) {
            println!("{}", u.info("Not registered. Nothing was changed."));
            return Ok(());
        }
        store.register(&loc, true)?;
        println!("{}", u.ok("Registered"));
    }
    let reg = store.register(&loc, false)?;
    let have_events = store.scope_status()?.iter().any(|sc| sc.toplevel == loc.toplevel && sc.events > 0);
    drop(store);
    if !have_events {
        println!("\n{}", u.step(2, "Import existing agent history"));
        if yes || ask("Read existing Claude Code and Codex history for this checkout?", true)? {
            run_import(None, None)?;
        }
    }
    if !yes {
        println!("\n{}", u.step(3, "Live capture (optional)"));
        offer_live_capture(u, "claude", "Claude Code", &reg.worktree_id)?;
        offer_live_capture(u, "codex", "Codex", &reg.worktree_id)?;
    }
    Ok(())
}

/// Bare `wai`: the interactive view, preceded by guided setup the first time in a checkout.
fn home(cwd: &std::path::Path) -> Result<()> {
    use std::io::IsTerminal;
    if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
        use clap::CommandFactory;
        Cli::command().print_help()?;
        println!();
        return Ok(());
    }
    let loc = git::locate(cwd).map_err(|_| wai::Error::Invalid("not inside a Git checkout; cd into one, or run `wai discover <folder>`".into()))?;
    let mut store = storage::Store::open(&storage::data_root()?)?;
    let registered = store.register(&loc, false).is_ok();
    drop(store);
    if !registered {
        run_init(cwd, false)?;
        if storage::Store::open(&storage::data_root()?)?.register(&loc, false).is_err() {
            return Ok(());
        }
    }
    open_ui(cwd)
}


fn run() -> Result<()> {
    let cli = Cli::parse();
    let cwd = match cli.dir {
        Some(d) => d,
        None => std::env::current_dir()?,
    };
    let Some(cmd) = cli.cmd else { return home(&cwd) };
    if matches!(cmd, Cmd::Pause | Cmd::Resume | Cmd::History { .. } | Cmd::Clear { .. } | Cmd::Remove { .. }) {
        let loc = git::locate(&cwd)?;
        let mut store = storage::Store::open(&storage::data_root()?)?;
        let reg = store.register(&loc, false).map_err(|_| wai::Error::Invalid(format!("{} is not registered", loc.toplevel.display())))?;
        let w = &reg.worktree_id;
        match cmd {
            Cmd::Pause => store.set_paused(w, true)?,
            Cmd::Resume => store.set_paused(w, false)?,
            Cmd::History { state } => store.set_collect_history(w, state == "on")?,
            Cmd::Clear { yes } | Cmd::Remove { yes } if !yes => return Err(wai::Error::Invalid("this deletes collected data; re-run with --yes".into())),
            Cmd::Clear { .. } => store.clear_worktree(w)?,
            Cmd::Remove { .. } => store.remove_worktree(w)?,
            _ => unreachable!(),
        }
        println!("ok");
        return Ok(());
    }
    match cmd {
        Cmd::Register { yes } => {
            let loc = git::locate(&cwd)?;
            let mut store = storage::Store::open(&storage::data_root()?)?;
            let r = store.register(&loc, yes)?;
            let u = Ui::stdout();
            if u.color {
                println!("{}", u.ok(&format!("{} {}", if r.newly_registered { "Registered" } else { "Already registered" }, loc.toplevel.display())));
                println!("{}", u.kv("project", &r.project_id));
                println!("{}", u.kv("worktree", &r.worktree_id));
                print!("{}", u.next_steps(&["wai import   read existing agent history", "wai          open the interactive view"]));
            } else {
                println!(
                    "{} {}\nproject {}\nworktree {}",
                    if r.newly_registered { "registered" } else { "already registered" },
                    loc.toplevel.display(), r.project_id, r.worktree_id
                );
                println!("\nnext: `wai import` reads existing agent history for this checkout, then `wai changes`.");
            }
        }
        Cmd::Status => {
            let store = storage::Store::open(&storage::data_root()?)?;
            let u = Ui::stdout();
            let all = store.scope_status()?;
            if u.color && all.is_empty() {
                println!("{}", u.info("No checkouts registered yet. Run `wai` inside a Git checkout."));
            }
            for sc in all {
                if u.color {
                    let dot = if sc.paused { u.yellow("●") } else if sc.live { u.green("●") } else { u.dim("●") };
                    println!(
                        "{dot} {}  {}",
                        u.bold(&sc.toplevel.display().to_string()),
                        u.dim(&format!(
                            "history {} · live {} · {} · {} events{}",
                            if sc.history { "on" } else { "off" },
                            if sc.live { "on" } else { "off" },
                            if sc.paused { "paused" } else { "active" },
                            sc.events,
                            if sc.pending > 0 { format!(" · {} pending", sc.pending) } else { String::new() }
                        ))
                    );
                } else {
                    println!(
                        "{}  history:{} live:{} paused:{}  events:{} pending:{}",
                        sc.toplevel.display(), if sc.history { "on" } else { "off" }, if sc.live { "on" } else { "off" },
                        if sc.paused { "yes" } else { "no" }, sc.events, sc.pending
                    );
                }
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
                GroupCmd::Add { name, paths, register, yes } => {
                    let paths = if paths.is_empty() { vec![cwd.clone()] } else { paths };
                    // validate every path first so a rejected selection changes nothing
                    let mut plan = Vec::new();
                    for p in &paths {
                        let loc = git::locate(&cwd.join(p))?; // relative paths resolve against -C
                        let known = store.register(&loc, false).is_ok();
                        if !(known || register && yes) {
                            return Err(wai::Error::Invalid(format!("{} is not registered; add --register --yes to register it explicitly", loc.toplevel.display())));
                        }
                        plan.push(loc);
                    }
                    for loc in plan {
                        let reg = store.register(&loc, register && yes)?;
                        let added = store.add_to_group(&name, &reg.project_id)?;
                        println!("{} {}", if added { "added" } else { "already a member:" }, loc.toplevel.display());
                    }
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
        Cmd::Search { query, group, provider, session, file, kind, from, to, limit, offset, reindex, json, tui } => {
            if tui {
                if group.is_some() || provider.is_some() || session.is_some() || file.is_some() || kind.is_some() || from.is_some() || to.is_some() || json {
                    return Err(wai::Error::Invalid("--tui searches the current checkout with plain terms; use the plain command for filters, --group or --json".into()));
                }
                let (store, wt, top) = open_scope(&cwd)?;
                let cmp = provenance::inspect(&store, &wt, &top)?;
                let mut app = wai::tui::App::new(cmp);
                app.set_grapher(tui_grapher(storage::Store::open(&storage::data_root()?)?, wt.clone(), top.clone()));
                app.set_searcher(tui_searcher(store, wt));
                let text = query.join(" ");
                app.open_search(if text.trim().is_empty() { None } else { Some(text.as_str()) });
                return run_tui(app);
            }
            let (mut store, scope): (storage::Store, Vec<(String, PathBuf)>) = match &group {
                Some(g) => {
                    let store = storage::Store::open(&storage::data_root()?)?;
                    let members = store.group_worktrees(g)?.into_iter().map(|(_, wt, top)| (wt, top)).collect();
                    (store, members)
                }
                None => {
                    let (store, wt, top) = open_scope(&cwd)?;
                    (store, vec![(wt, top)])
                }
            };
            let ids: Vec<String> = scope.iter().map(|(w, _)| w.clone()).collect();
            if reindex {
                store.rebuild_index(&ids)?;
            } else {
                store.index_pending(&ids)?;
            }
            let q = search::Query { text: query.join(" "), provider, session, file, field: kind, from, to, limit, offset };
            let page = store.search(&ids, &q)?;
            let label = |wt: &str| scope.iter().find(|(w, _)| w == wt).map(|(_, t)| t.to_string_lossy().into_owned()).unwrap_or_default();
            if json {
                let mut v = serde_json::to_value(&page).map_err(|e| wai::Error::Invalid(e.to_string()))?;
                for h in v["hits"].as_array_mut().into_iter().flatten() {
                    let wt = h["worktree_id"].as_str().unwrap_or("").to_string();
                    h["worktree"] = serde_json::Value::String(label(&wt));
                }
                println!("{}", serde_json::to_string_pretty(&v).map_err(|e| wai::Error::Invalid(e.to_string()))?);
            } else {
                for h in &page.hits {
                    let wt = if group.is_some() { format!(" {}", render::inline(&label(&h.worktree_id))) } else { String::new() };
                    println!(
                        "[{}] {} {} {}{}{} event:{}",
                        h.field,
                        h.provider.as_deref().unwrap_or("?"),
                        render::inline(h.session.as_deref().map(|s| &s[..s.len().min(8)]).unwrap_or("?")),
                        h.occurred_at.as_deref().unwrap_or("time unknown"),
                        h.path.as_deref().map(|p| format!(" {}", render::inline(p))).unwrap_or_default(),
                        wt,
                        &h.event_key[..h.event_key.len().min(12)]
                    );
                    println!("    {}", render::inline(&h.snippet.replace(['\n', '\r', '\t'], " ")));
                }
                if page.hits.is_empty() {
                    println!("no match in retained evidence (this does not prove the event never occurred)");
                }
                if page.more {
                    println!("more results: --offset {}", page.offset + page.limit);
                }
                if page.unknown_time_excluded > 0 {
                    println!("{} match(es) without a known time were excluded by the date filter", page.unknown_time_excluded);
                }
                if page.coverage.pending_events > 0 {
                    println!("index incomplete: {} of {} retained events not searchable yet", page.coverage.pending_events, page.coverage.retained_events);
                }
            }
        }
        Cmd::Graph { file, hunk, event, depth, json, group } => {
            let root = match (file, event) {
                (Some(path), None) => match hunk {
                    Some(0) => return Err(wai::Error::Invalid("--hunk is 1-based".into())),
                    Some(n) => graph::Root::Hunk { path, index: n - 1 },
                    None => graph::Root::File { path },
                },
                (None, Some(key)) => graph::Root::Event { key },
                _ => return Err(wai::Error::Invalid("give --file PATH [--hunk N] or --event KEY".into())),
            };
            let one = |store: &storage::Store, wt: &str, top: &std::path::Path| -> wai::Result<graph::Graph> {
                let cmp = provenance::inspect(store, wt, top)?;
                let events = store.events_compact(wt, graph_window(top, &cmp), None)?;
                graph::explore(&events, &cmp, top, root.clone(), depth)
            };
            if let Some(g) = group {
                let store = storage::Store::open(&storage::data_root()?)?;
                let members = store.group_worktrees(&g)?;
                let mut out = Vec::new();
                for (_, wt, top) in &members {
                    out.push((top.clone(), one(&store, wt, top)));
                }
                if json {
                    let v: Vec<_> = out
                        .iter()
                        .map(|(t, r)| match r {
                            Ok(g) => serde_json::json!({"worktree": t.to_string_lossy(), "graph": g}),
                            Err(e) => serde_json::json!({"worktree": t.to_string_lossy(), "error": e.to_string()}),
                        })
                        .collect();
                    println!("{}", serde_json::to_string_pretty(&v).map_err(|e| wai::Error::Invalid(e.to_string()))?);
                } else {
                    for (top, r) in &out {
                        println!("== {} ==", render::inline(&top.to_string_lossy()));
                        match r {
                            Ok(g) => print!("{}", graph::render(g)),
                            Err(e) => println!("no graph here: {}", render::inline(&e.to_string())),
                        }
                    }
                    println!("(independent graphs per checkout; nothing links evidence across repositories)");
                }
            } else {
                let (store, wt, top) = open_scope(&cwd)?;
                let g = one(&store, &wt, &top)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&g).map_err(|e| wai::Error::Invalid(e.to_string()))?);
                } else {
                    print!("{}", graph::render(&g));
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
                    println!("== {} ==", render::inline(&top.to_string_lossy()));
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
                print!("{}", Ui::stdout().changes(&render::changes(&c)));
                let collected = store.scope_status()?.iter().find(|sc| sc.toplevel == top).map_or(0, |sc| sc.events);
                if collected == 0 {
                    eprintln!("note: no evidence has been collected for this checkout yet. Run `wai import` to read existing agent history (or `wai hooks install` for live capture).");
                }
            }
        }
        Cmd::Pause | Cmd::Resume => unreachable!("handled in lifecycle"),
        Cmd::History { .. } | Cmd::Clear { .. } | Cmd::Remove { .. } => unreachable!("handled in lifecycle"),
        Cmd::Discover { path, depth } => {
            let d = git::discover(&cwd.join(&path), depth.min(4))?;
            let mut store = storage::Store::open(&storage::data_root()?)?;
            for c in &d.candidates {
                let known = git::locate(c).ok().is_some_and(|l| store.register(&l, false).is_ok());
                println!("{}\t{}", if known { "registered" } else { "new" }, render::inline(&c.to_string_lossy()));
            }
            if d.truncated {
                eprintln!("scan stopped after {} directories; results are incomplete", git::DISCOVERY_MAX_DIRS);
            }
        }
        Cmd::Capture { provider } => {
            // Never fail or block the agent: any problem is swallowed and the response stays neutral.
            use std::io::Read;
            let mut buf = Vec::new();
            let _ = std::io::stdin().take(wai::adapters::hook::MAX_RAW as u64 + 1).read_to_end(&mut buf);
            let p = if provider == "codex" { Provider::Codex } else { Provider::Claude };
            if let Ok(root) = storage::data_root() {
                let _ = wai::capture::capture(&root, p, &buf);
            }
            println!("{}", wai::capture::NEUTRAL_RESPONSE);
        }
        Cmd::Hooks { cmd } => match cmd {
            HooksCmd::Install { provider, config, yes } => {
                if !yes {
                    return Err(wai::Error::Invalid("installing hooks edits the agent's configuration; re-run with --yes".into()));
                }
                let path = match config { Some(c) => c, None => default_hook_config(&provider)? };
                let exe = std::env::current_exe()?.to_string_lossy().into_owned();
                let n = wai::capture::install(&path, &exe, &provider)?;
                println!("added {n} hook entr{} to {}", if n == 1 { "y" } else { "ies" }, path.display());
                if provider == "codex" {
                    println!("note: Codex asks you to trust new hooks before they run");
                }
            }
            HooksCmd::Uninstall { provider, config } => {
                let path = match config { Some(c) => c, None => default_hook_config(&provider)? };
                println!("removed {} Wai hook entries from {}", wai::capture::uninstall(&path)?, path.display());
            }
        },
        Cmd::Live { off } => {
            let loc = git::locate(&cwd)?;
            let mut store = storage::Store::open(&storage::data_root()?)?;
            let reg = store.register(&loc, false).map_err(|_| wai::Error::Invalid(format!("{} is not registered; run `wai register --yes`", loc.toplevel.display())))?;
            store.set_live_capture(&reg.worktree_id, !off)?;
            println!("live capture {} for {}", if off { "disabled" } else { "enabled" }, loc.toplevel.display());
        }
        Cmd::Sessions => {
            let (store, wt, _) = open_scope(&cwd)?;
            print!("{}", render::sessions(&store.events_for_sessions(&wt, None)?));
        }
        Cmd::Import { provider, file } => run_import(provider.as_deref(), file.as_deref())?,
        Cmd::Init { yes } => run_init(&cwd, yes)?,
    }
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        let u = Ui::stderr();
        let msg = e.to_string();
        if u.color {
            eprintln!("{}", u.err(&msg));
            if msg.contains("not registered") {
                eprintln!("{}", u.dim("    Run `wai` in this checkout to set it up."));
            } else if msg.contains("not a Git") || msg.contains("not inside a Git") {
                eprintln!("{}", u.dim("    Wai works inside a Git checkout: cd into one, or run `wai discover <folder>`."));
            }
        } else {
            eprintln!("wai: {msg}");
        }
        std::process::exit(1);
    }
}
