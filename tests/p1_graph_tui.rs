//! TUI evidence graph view (#8 section 7): g opens it, Enter explores, Esc goes back step by step.
use ratatui::backend::TestBackend;
use ratatui::Terminal;
use std::cell::RefCell;
use std::rc::Rc;
use wai::graph::{Edge, Graph, Node, Root};
use wai::provenance::{Block, Claim, Comparison, FileReport, HunkReport, Reference, Side};
use wai::search::{Coverage, Hit, Page};
use wai::tui::{App, Key, Mode};

fn cmp() -> Comparison {
    let r = Reference { event_key: "k".into(), kind: "file.edit.completed".into(), provider: "codex".into(), native_id: "exec-1".into() };
    let attributed = HunkReport {
        block: Block { old_pos: 1, removed: vec!["a".into()], added: vec!["b".into()] },
        claims: vec![Claim { claim: "current_attribution", status: "inferred", rule: "CP-03", reasons: vec!["exact_removed_added_lines"], evidence: vec![r], prompt: None }],
        unknown: false,
    };
    let unknown = HunkReport { block: Block { old_pos: 9, removed: vec![], added: vec!["manual".into()] }, claims: vec![], unknown: true };
    Comparison { id: "0".repeat(64), attempts: vec![], files: vec![FileReport { path: "src/calc.py".into(), side: Side::Unstaged, hunks: vec![attributed, unknown], unsupported: None, file_claims: vec![] }] }
}

fn node(id: &str, kind: &'static str, label: &str, distance: usize) -> Node {
    Node { id: id.into(), kind, label: label.into(), state: if kind == "hunk" { "current" } else { "historical" }, worktree: "/w".into(), distance }
}

#[allow(clippy::too_many_arguments)]
fn edge(from: &str, to: &str, kind: &'static str, status: &'static str, rule: &str, limitation: Option<&'static str>, competing: bool) -> Edge {
    Edge { from: from.into(), to: to.into(), kind, status, rule: rule.into(), method: "graph.v1", reasons: vec!["exact_removed_added_lines".into()], evidence: vec!["abcdef0123456789abcdef".into()], limitation, competing }
}

/// Graph rooted at an event: its session and its (inferred) task context.
fn fake_event_graph(root: &str) -> Graph {
    Graph {
        root: root.into(),
        comparison_id: "0".repeat(64),
        depth: 2,
        nodes: vec![node(root, "event", "the effect", 0), node("event:0000prompt0000", "prompt", "prompt: fix \u{1b}[31mit\u{7}", 1), node("session:s1", "session", "session s1", 1)],
        edges: vec![edge(root, "event:0000prompt0000", "task_context", "inferred", "G-TC1", Some("adjacency, not proof"), false), edge(root, "session:s1", "belongs_to", "observed", "native-session", None, false)],
        truncated: vec![],
        gaps: vec![],
    }
}

/// root -> event(effect) -> prompt, plus an unrelated second edge from the root.
fn fake_graph(root: &str, label: &str) -> Graph {
    Graph {
        root: root.into(),
        comparison_id: "0".repeat(64),
        depth: 2,
        nodes: vec![node(root, "hunk", label, 0), node("event:abcdef0123456789", "event", "file.edit.completed: src/calc.py", 1), node("event:0000prompt0000", "prompt", "prompt: fix \u{1b}[31mit\u{7}", 2), node("session:s1", "session", "session s1", 1)],
        edges: vec![
            edge(root, "event:abcdef0123456789", "current_attribution", "inferred", "CP-03", Some("no independent before/after state"), true),
            edge("event:abcdef0123456789", "event:0000prompt0000", "task_context", "inferred", "G-TC1", Some("adjacency, not proof"), false),
            edge("event:abcdef0123456789", "session:s1", "belongs_to", "observed", "native-session", None, false),
        ],
        truncated: vec!["degree_limit: something".into()],
        gaps: vec!["No verification relation is shown".into()],
    }
}

fn screen_sized(app: &mut App, w: u16, h: u16) -> String {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| app.draw(f)).unwrap();
    let buf = t.backend().buffer().clone();
    (0..buf.area.height).map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>()).collect::<Vec<_>>().join("\n")
}

fn screen(app: &mut App) -> String {
    screen_sized(app, 130, 24)
}

type Roots = Rc<RefCell<Vec<Root>>>;

fn app_with_grapher() -> (App, Roots) {
    let roots: Roots = Rc::default();
    let log = roots.clone();
    let mut app = App::new(cmp());
    app.set_grapher(Box::new(move |_, r| {
        log.borrow_mut().push(r.clone());
        match &r {
            Root::Hunk { path, index } => Ok(fake_graph(&format!("hunk:{path}#{index}"), "calc hunk")),
            Root::File { path } => Ok(fake_graph(&format!("file:{path}"), "calc file")),
            Root::Event { key } => Ok(fake_event_graph(&format!("event:{key}"))),
        }
    }));
    (app, roots)
}

#[test]
fn g_opens_the_graph_for_the_selected_hunk_or_file_and_esc_returns_to_the_same_selection() {
    let (mut app, roots) = app_with_grapher();
    // first row is the file
    app.handle(Key::Char('g'));
    assert_eq!(app.mode(), Mode::Graph);
    assert_eq!(roots.borrow()[0], Root::File { path: "src/calc.py".into() });
    assert!(screen(&mut app).contains("Evidence graph"));
    assert!(!app.handle(Key::Esc));
    assert_eq!(app.mode(), Mode::Changes);
    // second hunk row
    app.handle(Key::Down);
    app.handle(Key::Down);
    app.handle(Key::Char('g'));
    assert_eq!(roots.borrow()[1], Root::Hunk { path: "src/calc.py".into(), index: 1 });
    app.handle(Key::Esc);
    let s = screen(&mut app);
    assert!(s.contains("@9 ") && s.contains("unknown") && s.contains("Evidence"), "back in the changes view: {s}");
    app.handle(Key::Up); // selection still works and was not lost
    app.handle(Key::Char('g'));
    assert_eq!(roots.borrow()[2], Root::Hunk { path: "src/calc.py".into(), index: 0 });
    // Esc twice from the changes view quits only on the second
    app.handle(Key::Esc);
    assert!(app.handle(Key::Esc));
}

#[test]
fn relations_show_status_rule_limit_evidence_and_gaps() {
    let (mut app, _) = app_with_grapher();
    app.handle(Key::Down);
    app.handle(Key::Char('g'));
    let s = screen(&mut app);
    assert!(s.contains("current_attribution [Inferred; CP-03] competing"), "{s}");
    assert!(s.contains("task_context [Inferred; G-TC1]") && s.contains("belongs_to [Observed; native-session]"), "{s}");
    // the Claim pane explains the selected relation
    assert!(s.contains("current_attribution - Inferred") && s.contains("limit: no independent before/after state"), "{s}");
    assert!(s.contains("Competing candidate") && s.contains("evidence: abcdef0123456789"), "{s}");
    assert!(s.contains("truncated: degree_limit") && s.contains("gap: No verification relation"), "{s}");
    app.handle(Key::Down); // rows are ordered by relation kind: belongs_to next
    assert!(screen(&mut app).contains("belongs_to - Observed"));
    app.handle(Key::Down);
    assert!(screen(&mut app).contains("task_context - Inferred"));
    app.handle(Key::Char('j'));
    app.handle(Key::Char('j'));
    app.handle(Key::Char('j')); // clamps at the last row
    app.handle(Key::Char('k'));
}

#[test]
fn enter_explores_the_neighbour_and_esc_walks_back_one_level_at_a_time() {
    let (mut app, roots) = app_with_grapher();
    app.handle(Key::Down);
    app.handle(Key::Char('g')); // root: hunk 1; first relation leads to the effect event
    assert!(screen(&mut app).contains("level 1"));
    app.handle(Key::Enter);
    assert_eq!(roots.borrow().len(), 2);
    assert!(matches!(&roots.borrow()[1], Root::Event { key } if key == "abcdef0123456789"));
    assert!(screen(&mut app).contains("level 2"));
    // rows of the event graph: belongs_to(session) first, then task_context(prompt)
    app.handle(Key::Enter); // a session is a hub and cannot be explored
    let s = screen(&mut app);
    assert!(s.contains("cannot be explored further") && s.contains("level 2"), "{s}");
    assert_eq!(roots.borrow().len(), 2, "no new level was pushed");
    app.handle(Key::Down);
    app.handle(Key::Enter); // the prompt can
    assert!(matches!(&roots.borrow()[2], Root::Event { key } if key == "0000prompt0000"));
    assert!(screen(&mut app).contains("level 3"));
    for level in [2, 1] {
        app.handle(Key::Esc);
        assert_eq!(app.mode(), Mode::Graph);
        assert!(screen(&mut app).contains(&format!("level {level}")));
    }
    app.handle(Key::Esc);
    assert_eq!(app.mode(), Mode::Changes);
    assert!(screen(&mut app).contains("@1 ") && screen(&mut app).contains("inferred"), "original selection is intact");
}

#[test]
fn failures_missing_grapher_and_empty_selection_give_a_notice_not_a_crash() {
    let mut app = App::new(cmp());
    app.handle(Key::Char('g'));
    assert_eq!(app.mode(), Mode::Changes);
    assert!(screen(&mut app).contains("graph is not available here"));
    app.set_grapher(Box::new(|_, _| Err("boom".into())));
    app.handle(Key::Char('g'));
    assert!(screen(&mut app).contains("graph failed: boom"));
    app.handle(Key::Down); // the notice is cleared by the next key
    assert!(!screen(&mut app).contains("graph failed"));
    let mut empty = App::new(Comparison { id: "0".repeat(64), attempts: vec![], files: vec![] });
    empty.set_grapher(Box::new(|_, _| Err("never called".into())));
    empty.handle(Key::Char('g'));
    assert!(screen(&mut empty).contains("nothing selected to explore"));
}

#[test]
fn recorded_text_in_the_graph_cannot_reach_the_terminal_as_controls() {
    let (mut app, _) = app_with_grapher();
    app.handle(Key::Down);
    app.handle(Key::Char('g'));
    app.handle(Key::Enter);
    app.handle(Key::Down);
    let mut t = Terminal::new(TestBackend::new(130, 24)).unwrap();
    t.draw(|f| app.draw(f)).unwrap();
    let buf = t.backend().buffer().clone();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            assert!(!buf[(x, y)].symbol().chars().any(char::is_control), "control char at {x},{y}");
        }
    }
    assert!(screen(&mut app).contains("fix"), "the text itself is still shown");
}

#[test]
fn tiny_terminals_do_not_panic_in_graph_view() {
    let (mut app, _) = app_with_grapher();
    app.handle(Key::Down);
    app.handle(Key::Char('g'));
    for (w, h) in [(1, 1), (10, 3), (30, 6), (60, 10)] {
        let _ = screen_sized(&mut app, w, h);
    }
    app.handle(Key::Char('?'));
    assert!(screen_sized(&mut app, 130, 24).contains("never causal"));
}

#[test]
fn from_a_search_result_ctrl_g_opens_the_graph_of_that_event() {
    let (mut app, roots) = app_with_grapher();
    app.set_searcher(Box::new(|_| {
        Ok(Page {
            hits: vec![Hit { event_key: "feedfacecafe0123".into(), worktree_id: "w".into(), field: "prompt".into(), provider: None, session: None, path: None, occurred_at: None, snippet: "«x»".into(), rank: -1.0 }],
            offset: 0,
            limit: 50,
            more: false,
            coverage: Coverage { retained_events: 1, indexed_events: 1, pending_events: 0 },
            unknown_time_excluded: 0,
        })
    }));
    app.handle(Key::Graph); // nothing searched yet: still the changes view, graph of the selected change
    assert_eq!(roots.borrow().len(), 1);
    app.handle(Key::Esc);
    app.handle(Key::Search);
    app.handle(Key::Graph); // no result selected yet
    assert_eq!(app.mode(), Mode::Search);
    for c in "x".chars() {
        app.handle(Key::Char(c));
    }
    app.handle(Key::Enter);
    app.handle(Key::Graph);
    assert_eq!(app.mode(), Mode::Graph);
    assert_eq!(roots.borrow()[1], Root::Event { key: "feedfacecafe0123".into() });
    app.handle(Key::Esc);
    assert_eq!(app.mode(), Mode::Search, "Esc returns to the search results it came from");
    assert!(screen(&mut app).contains("«x»"));
}
