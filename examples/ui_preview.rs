//! Renders the TUI of a registered checkout to plain text (layout check; colours are not shown).
//! Usage: cargo run --example ui_preview -- <checkout> [width] [height] [tab]
use ratatui::{backend::TestBackend, Terminal};
use wai::{git, provenance, render, storage, tui::{App, Key}};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let top = std::path::PathBuf::from(&a[1]);
    let (w, h): (u16, u16) = (a.get(2).and_then(|x| x.parse().ok()).unwrap_or(120), a.get(3).and_then(|x| x.parse().ok()).unwrap_or(34));
    let loc = git::locate(&top).unwrap();
    let mut store = storage::Store::open(&storage::data_root().unwrap()).unwrap();
    let wt = store.register(&loc, false).unwrap().worktree_id;
    let mut app = App::new(provenance::inspect(&store, &wt, &loc.toplevel).unwrap());
    app.set_turns(render::turns(&store.events_detailed(&wt).unwrap()));
    let (cs, cwt, ctop) = (storage::Store::open(&storage::data_root().unwrap()).unwrap(), wt.clone(), loc.toplevel.clone());
    app.set_commits(git::log(&loc.toplevel, 50).unwrap(), Box::new(move |sha| provenance::inspect_commit(&cs, &cwt, &ctop, sha).map_err(|e| e.to_string())));
    app.set_status("history on · live on · 1962 events".into());
    for k in a.get(4).map(|s| s.as_str()).unwrap_or("").chars() {
        app.handle(match k { 'j' => Key::Down, '\t' => Key::Tab, '\n' => Key::Enter, c => Key::Char(c) });
    }
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| app.draw(f)).unwrap();
    let buf = t.backend().buffer().clone();
    for y in 0..buf.area.height {
        println!("{}", (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>().trim_end());
    }
}
