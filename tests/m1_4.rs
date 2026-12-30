use ratatui::backend::TestBackend;
use ratatui::Terminal;
use wai::provenance::{Block, Claim, Comparison, FileReport, HunkReport, Reference, Side};
use wai::tui::{App, Key};

fn cmp() -> Comparison {
    let r = Reference { event_key: "k".into(), kind: "file.edit.completed".into(), provider: "codex".into(), native_id: "exec-1".into() };
    let attributed = HunkReport {
        block: Block { old_pos: 1, removed: vec!["a".into()], added: vec!["b".into()] },
        claims: vec![Claim { claim: "current_attribution", status: "inferred", rule: "CP-03", reasons: vec!["exact_removed_added_lines"], evidence: vec![r], prompt: Some("fix it\u{1b}[31m".into()) }],
        unknown: false,
    };
    let unknown = HunkReport { block: Block { old_pos: 9, removed: vec![], added: vec!["manual".into()] }, claims: vec![], unknown: true };
    Comparison { id: "0".repeat(64), attempts: vec![], files: vec![FileReport { path: "src/calc.py".into(), side: Side::Unstaged, hunks: vec![attributed, unknown], unsupported: None, file_claims: vec![] }] }
}

fn screen(app: &mut App) -> String {
    let mut t = Terminal::new(TestBackend::new(100, 20)).unwrap();
    t.draw(|f| app.draw(f)).unwrap();
    let buf = t.backend().buffer().clone();
    (0..buf.area.height).map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>()).collect::<Vec<_>>().join("\n")
}

#[test]
fn navigate_shows_claim_source_prompt_and_unknown() {
    let mut app = App::new(cmp());
    let s = screen(&mut app);
    assert!(s.contains("src/calc.py") && s.contains("@1 ") && s.contains("inferred") && s.contains("@9 ") && s.contains("unknown"), "{s}");
    app.handle(Key::Down); // first hunk
    let s = screen(&mut app);
    assert!(s.contains("current_attribution") && s.contains("inferred · CP-03") && s.contains("source  codex file.edit.completed exec-1") && s.contains("prompt  fix it"), "{s}");
    app.handle(Key::Down);
    assert!(screen(&mut app).contains("No recorded agent action matches"));
    app.handle(Key::Down); // clamps at the end
    app.handle(Key::Up);
    assert!(screen(&mut app).contains("+manual") || screen(&mut app).contains("Evidence"));
}

#[test]
fn recorded_terminal_escapes_never_reach_the_screen() {
    let mut app = App::new(cmp());
    app.handle(Key::Down);
    assert!(!screen(&mut app).contains('\u{1b}'));
}

#[test]
fn quit_and_empty_state() {
    let mut app = App::new(Comparison { id: "0".repeat(64), files: vec![], attempts: vec![] });
    assert!(screen(&mut app).contains("No changes"));
    assert!(!app.handle(Key::Down));
    assert!(app.handle(Key::Quit));
}
