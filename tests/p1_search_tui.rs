//! TUI search screen (#10 section 8): open, type, run, navigate, go back without losing state.
use ratatui::backend::TestBackend;
use ratatui::Terminal;
use std::cell::RefCell;
use std::rc::Rc;
use wai::provenance::Comparison;
use wai::search::{Coverage, Hit, Page};
use wai::tui::{App, Key, Mode};

fn empty() -> Comparison {
    Comparison { id: "0".repeat(64), attempts: vec![], files: vec![] }
}

fn hit(field: &str, snippet: &str) -> Hit {
    Hit {
        event_key: "ev-1234".into(),
        worktree_id: "w".into(),
        field: field.into(),
        provider: Some("claude-code".into()),
        session: Some("sess-1".into()),
        path: None,
        occurred_at: Some("2026-12-01T10:00:00Z".into()),
        snippet: snippet.into(),
        rank: -1.0,
    }
}

fn page(hits: Vec<Hit>, pending: i64, more: bool) -> Page {
    Page { hits, offset: 0, limit: 50, more, coverage: Coverage { retained_events: 10, indexed_events: 10 - pending, pending_events: pending }, unknown_time_excluded: 0 }
}

fn screen_sized(app: &mut App, w: u16, h: u16) -> String {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| app.draw(f)).unwrap();
    let buf = t.backend().buffer().clone();
    (0..buf.area.height).map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>()).collect::<Vec<_>>().join("\n")
}

fn screen(app: &mut App) -> String {
    screen_sized(app, 110, 20)
}

fn type_text(app: &mut App, s: &str) {
    for c in s.chars() {
        app.handle(Key::Char(c));
    }
}

#[test]
fn open_type_run_navigate_and_return_keeps_query_and_results() {
    let calls: Rc<RefCell<Vec<String>>> = Rc::default();
    let log = calls.clone();
    let mut app = App::new(empty());
    app.set_searcher(Box::new(move |q| {
        log.borrow_mut().push(q.to_string());
        Ok(page(vec![hit("prompt", "add «retry» logic"), hit("command", "cargo test «retry»")], 0, false))
    }));
    assert_eq!(app.mode(), Mode::Changes);
    assert!(!app.handle(Key::Search));
    assert_eq!(app.mode(), Mode::Search);
    let s = screen(&mut app);
    assert!(s.contains("Search") && s.contains("Type a query"), "{s}");

    // 'q', 'j', 'k', '?' are text while searching, not commands
    type_text(&mut app, "qjk? retry");
    assert_eq!(app.mode(), Mode::Search);
    assert!(screen(&mut app).contains("qjk? retry"));
    assert!(calls.borrow().is_empty(), "typing alone does not run a query");
    app.handle(Key::Backspace);
    app.handle(Key::Char('y'));
    app.handle(Key::Enter);
    assert_eq!(*calls.borrow(), vec!["qjk? retry".to_string()]);
    let s = screen(&mut app);
    assert!(s.contains("[prompt] add «retry» logic") && s.contains("[command] cargo test"), "{s}");
    assert!(s.contains("prompt match") && s.contains("provider: claude-code") && s.contains("source event: ev-1234"), "{s}");

    app.handle(Key::Down);
    assert!(screen(&mut app).contains("command match"));
    app.handle(Key::Down); // clamps
    app.handle(Key::Up);
    assert!(screen(&mut app).contains("prompt match"));

    // back and forth keeps query and results; Esc leaves search without quitting
    assert!(!app.handle(Key::Esc));
    assert_eq!(app.mode(), Mode::Changes);
    assert!(screen(&mut app).contains("No changes in this checkout."));
    app.handle(Key::Search);
    let s = screen(&mut app);
    assert!(s.contains("qjk? retry") && s.contains("[prompt] add «retry» logic"), "{s}");
    assert_eq!(calls.borrow().len(), 1, "returning does not re-run the query");
    // Esc in the changes list still quits
    app.handle(Key::Esc);
    assert!(app.handle(Key::Esc));
}

#[test]
fn empty_partial_truncated_and_failed_searches_are_distinguishable() {
    let mut n = 0;
    let mut app = App::new(empty());
    app.set_searcher(Box::new(move |q| {
        n += 1;
        match q {
            "none" => Ok(page(vec![], 0, false)),
            "partial" => Ok(page(vec![hit("path", "src/«lib».rs")], 7, true)),
            _ => Err(format!("boom {n}")),
        }
    }));
    app.open_search(Some("none"));
    let s = screen(&mut app);
    assert!(s.contains("No match in retained evidence"), "{s}");
    for (q, expect) in [("partial", "Index incomplete: 7"), ("partial", "More results exist"), ("fails", "search failed: boom")] {
        for _ in 0..4 {
            app.handle(Key::Backspace);
        }
        for _ in 0..7 {
            app.handle(Key::Backspace);
        }
        type_text(&mut app, q);
        app.handle(Key::Enter);
        let s = screen(&mut app);
        assert!(s.contains(expect), "{q}: {s}");
    }
    // a failed query shows no stale results from the previous one
    assert!(!screen(&mut app).contains("src/«lib»"));
    // an empty input never calls the searcher
    for _ in 0..20 {
        app.handle(Key::Backspace);
    }
    app.handle(Key::Enter);
    let s = screen(&mut app);
    assert!(s.contains("boom 4") && !s.contains("boom 5"), "no new call was made: {s}");
}

#[test]
fn recorded_text_cannot_reach_the_terminal_as_control_sequences() {
    let mut app = App::new(empty());
    app.set_searcher(Box::new(|_| Ok(page(vec![hit("prompt", "evil \u{1b}]0;pwned\u{7} \u{1b}[31mred\nsecond")], 0, false))));
    app.open_search(Some("evil"));
    let mut t = Terminal::new(TestBackend::new(110, 20)).unwrap();
    t.draw(|f| app.draw(f)).unwrap();
    let buf = t.backend().buffer().clone();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            assert!(!buf[(x, y)].symbol().chars().any(char::is_control), "control char on screen at {x},{y}");
        }
    }
    // the query line itself is rendered safely too
    app.handle(Key::Char('\u{1b}'));
    app.handle(Key::Char('\u{7}'));
    let s = screen(&mut app);
    assert!(!s.contains('\u{1b}') && !s.contains('\u{7}'));
}

#[test]
fn tiny_terminals_and_missing_searcher_do_not_panic() {
    let mut app = App::new(empty());
    app.handle(Key::Search);
    type_text(&mut app, "x");
    app.handle(Key::Enter);
    assert!(screen(&mut app).contains("search is not available here"));
    app.set_searcher(Box::new(|_| Ok(page((0..300).map(|i| hit("prompt", &format!("row {i}"))).collect(), 0, true))));
    app.handle(Key::Enter);
    for (w, h) in [(1, 1), (10, 3), (20, 5), (40, 8)] {
        let _ = screen_sized(&mut app, w, h);
    }
    for _ in 0..500 {
        app.handle(Key::Down);
    }
    assert!(screen(&mut app).contains("row 299") || screen(&mut app).contains("Results"));
}
