//! Minimal Ratatui interface: changes list on the left, evidence detail on the right.
use crate::provenance::{Comparison, FileReport, HunkReport};
use crate::search::{Hit, Page};
use crate::render::inline as safe;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Text};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

pub struct App {
    pub cmp: Comparison,
    /// (file index, hunk index) — hunk None for file-level rows
    rows: Vec<(usize, Option<usize>)>,
    pub state: ListState,
    pub show_help: bool,
    mode: Mode,
    search: SearchState,
    searcher: Option<Searcher>,
}

/// Runs one query for the TUI. Errors are shown in the status line, never panic.
pub type Searcher = Box<dyn FnMut(&str) -> std::result::Result<Page, String>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Changes,
    Search,
}

#[derive(Default)]
struct SearchState {
    input: String,
    hits: Vec<Hit>,
    list: ListState,
    /// status of the last run: none yet / message to show instead of results
    status: String,
    ran: bool,
    more: bool,
    pending: i64,
    unknown_time: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Down,
    Up,
    Quit,
    Help,
    Other,
    /// a typed character (interpreted by the current mode)
    Char(char),
    Backspace,
    Enter,
    Esc,
    /// open or close the search screen (Ctrl+F)
    Search,
}

impl App {
    pub fn new(cmp: Comparison) -> App {
        let mut rows = Vec::new();
        for (i, f) in cmp.files.iter().enumerate() {
            rows.push((i, None));
            for h in 0..f.hunks.len() {
                rows.push((i, Some(h)));
            }
        }
        let mut state = ListState::default();
        if !rows.is_empty() {
            state.select(Some(0));
        }
        App { cmp, rows, state, show_help: false, mode: Mode::Changes, search: SearchState::default(), searcher: None }
    }

    pub fn set_searcher(&mut self, s: Searcher) {
        self.searcher = Some(s);
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Open the search screen, optionally with a prefilled query that is run immediately.
    pub fn open_search(&mut self, initial: Option<&str>) {
        self.mode = Mode::Search;
        if let Some(q) = initial {
            self.search.input = q.to_string();
            self.run_search();
        }
    }

    fn run_search(&mut self) {
        let q = self.search.input.trim().to_string();
        if q.is_empty() {
            return;
        }
        let Some(searcher) = self.searcher.as_mut() else {
            self.search.status = "search is not available here".into();
            return;
        };
        self.search.ran = true;
        match searcher(&q) {
            Ok(page) => {
                self.search.status.clear();
                self.search.more = page.more;
                self.search.pending = page.coverage.pending_events;
                self.search.unknown_time = page.unknown_time_excluded;
                self.search.hits = page.hits;
                self.search.list.select(if self.search.hits.is_empty() { None } else { Some(0) });
            }
            Err(e) => {
                // keep previous results out of view: they belong to a different query
                self.search.hits.clear();
                self.search.list.select(None);
                self.search.status = format!("search failed: {e}");
            }
        }
    }

    fn handle_search(&mut self, k: Key) -> bool {
        let n = self.search.hits.len();
        match k {
            Key::Esc | Key::Search => self.mode = Mode::Changes,
            Key::Quit => return true,
            Key::Enter => self.run_search(),
            Key::Backspace => {
                self.search.input.pop();
            }
            Key::Char(c) if !c.is_control() && self.search.input.chars().count() < 256 => self.search.input.push(c),
            Key::Down if n > 0 => self.search.list.select(Some((self.search.list.selected().unwrap_or(0) + 1).min(n - 1))),
            Key::Up if n > 0 => self.search.list.select(Some(self.search.list.selected().unwrap_or(0).saturating_sub(1))),
            Key::Help => self.show_help = !self.show_help,
            _ => {}
        }
        false
    }

    /// Returns true when the app should exit.
    pub fn handle(&mut self, k: Key) -> bool {
        if k == Key::Search {
            self.mode = if self.mode == Mode::Search { Mode::Changes } else { Mode::Search };
            return false;
        }
        if self.mode == Mode::Search {
            return self.handle_search(k);
        }
        let n = self.rows.len();
        match k {
            Key::Esc | Key::Char('q') => return true,
            Key::Char('j') => return self.handle(Key::Down),
            Key::Char('k') => return self.handle(Key::Up),
            Key::Char('?') => self.show_help = !self.show_help,
            Key::Quit => return true,
            Key::Help => self.show_help = !self.show_help,
            Key::Down if n > 0 => self.state.select(Some((self.state.selected().unwrap_or(0) + 1).min(n - 1))),
            Key::Up if n > 0 => self.state.select(Some(self.state.selected().unwrap_or(0).saturating_sub(1))),
            _ => {}
        }
        false
    }

    fn selected(&self) -> Option<(&FileReport, Option<&HunkReport>)> {
        let (fi, hi) = *self.rows.get(self.state.selected()?)?;
        let f = &self.cmp.files[fi];
        Some((f, hi.map(|h| &f.hunks[h])))
    }

    fn detail(&self) -> Text<'static> {
        let mut lines: Vec<Line> = Vec::new();
        let Some((f, h)) = self.selected() else { return Text::from("No changes in this checkout.") };
        lines.push(Line::styled(safe(&f.path), Style::new().add_modifier(Modifier::BOLD)));
        if let Some(u) = f.unsupported {
            lines.push(Line::from(format!("unsupported comparison: {u}")));
        }
        let claims = match h {
            Some(h) => {
                lines.push(Line::from(format!("old line {}  -{} +{}", h.block.old_pos, h.block.removed.len(), h.block.added.len())));
                for l in &h.block.removed {
                    lines.push(Line::from(format!("-{}", safe(l))));
                }
                for l in &h.block.added {
                    lines.push(Line::from(format!("+{}", safe(l))));
                }
                if h.unknown {
                    lines.push(Line::from(""));
                    lines.push(Line::from("Unknown: no supported evidence links this change to a recorded action."));
                }
                h.claims.iter().collect::<Vec<_>>()
            }
            None => f.file_claims.iter().collect(),
        };
        for c in claims {
            lines.push(Line::from(""));
            lines.push(Line::styled(format!("{} [{}; {}]", c.claim, c.status, c.rule), Style::new().add_modifier(Modifier::BOLD)));
            lines.push(Line::from(format!("  why: {}", c.reasons.join(", "))));
            for r in &c.evidence {
                lines.push(Line::from(format!("  source: {} {} {}", r.provider, r.kind, safe(&r.native_id))));
            }
            if let Some(p) = &c.prompt {
                lines.push(Line::from(format!("  prompt: {}", safe(p.lines().next().unwrap_or("")))));
            }
        }
        Text::from(lines)
    }

    fn search_detail(&self) -> Text<'static> {
        let st = &self.search;
        let mut lines: Vec<Line> = Vec::new();
        if !st.status.is_empty() {
            lines.push(Line::from(safe(&st.status)));
            return Text::from(lines);
        }
        if !st.ran {
            return Text::from("Type a query and press Enter. Terms are literal; \"quoted text\" is a phrase.");
        }
        let Some(h) = st.list.selected().and_then(|i| st.hits.get(i)) else {
            return Text::from("No match in retained evidence. This does not prove the event never occurred.");
        };
        lines.push(Line::styled(format!("{} match", h.field), Style::new().add_modifier(Modifier::BOLD)));
        lines.push(Line::from(format!("provider: {}", safe(h.provider.as_deref().unwrap_or("unknown")))));
        lines.push(Line::from(format!("session: {}", safe(h.session.as_deref().unwrap_or("unknown")))));
        lines.push(Line::from(format!("time: {}", safe(h.occurred_at.as_deref().unwrap_or("unknown")))));
        if let Some(p) = &h.path {
            lines.push(Line::from(format!("path: {}", safe(p))));
        }
        lines.push(Line::from(format!("source event: {}", safe(&h.event_key))));
        lines.push(Line::from(""));
        lines.push(Line::from(safe(&h.snippet)));
        if st.more {
            lines.push(Line::from(""));
            lines.push(Line::from("More results exist; narrow the query (use `wai search --offset` for pages)."));
        }
        if st.pending > 0 {
            lines.push(Line::from(format!("Index incomplete: {} retained events are not searchable yet.", st.pending)));
        }
        if st.unknown_time > 0 {
            lines.push(Line::from(format!("{} match(es) without a known time were excluded.", st.unknown_time)));
        }
        Text::from(lines)
    }

    fn draw_search(&mut self, f: &mut Frame) {
        let outer = Layout::default().direction(Direction::Vertical).constraints([Constraint::Length(3), Constraint::Min(3), Constraint::Length(1)]).split(f.area());
        let input = Paragraph::new(format!("{}_", safe(&self.search.input))).block(Block::default().borders(Borders::ALL).title("Search"));
        f.render_widget(input, outer[0]);
        let cols = Layout::default().direction(Direction::Horizontal).constraints([Constraint::Percentage(45), Constraint::Percentage(55)]).split(outer[1]);
        let items: Vec<ListItem> = self
            .search
            .hits
            .iter()
            .map(|h| ListItem::new(format!("[{}] {}", h.field, safe(&h.snippet.replace(['\n', '\r', '\t'], " ")))))
            .collect();
        let list = List::new(items).block(Block::default().borders(Borders::ALL).title("Results")).highlight_style(Style::new().add_modifier(Modifier::REVERSED));
        f.render_stateful_widget(list, cols[0], &mut self.search.list);
        let detail = Paragraph::new(self.search_detail()).wrap(Wrap { trim: false }).block(Block::default().borders(Borders::ALL).title("Source"));
        f.render_widget(detail, cols[1]);
        let footer = if self.show_help { "type to edit   Enter: search   Up/Down: results   Esc or Ctrl+F: back to changes   Lexical match only" } else { "Enter search  Esc back  Ctrl+F toggle" };
        f.render_widget(Paragraph::new(footer), outer[2]);
    }

    pub fn draw(&mut self, f: &mut Frame) {
        if self.mode == Mode::Search {
            return self.draw_search(f);
        }
        let outer = Layout::default().direction(Direction::Vertical).constraints([Constraint::Min(3), Constraint::Length(1)]).split(f.area());
        let cols = Layout::default().direction(Direction::Horizontal).constraints([Constraint::Percentage(40), Constraint::Percentage(60)]).split(outer[0]);
        let items: Vec<ListItem> = self
            .rows
            .iter()
            .map(|(fi, hi)| {
                let file = &self.cmp.files[*fi];
                match hi {
                    None => ListItem::new(format!("{} ({:?})", safe(&file.path), file.side)),
                    Some(h) => {
                        let hunk = &file.hunks[*h];
                        let tag = hunk.claims.iter().find(|c| c.claim == "current_attribution").map_or(if hunk.unknown { "unknown" } else { "candidate" }, |c| c.status);
                        ListItem::new(format!("  hunk @{} [{tag}]", hunk.block.old_pos))
                    }
                }
            })
            .collect();
        let list = List::new(items).block(Block::default().borders(Borders::ALL).title("Changes")).highlight_style(Style::new().add_modifier(Modifier::REVERSED));
        f.render_stateful_widget(list, cols[0], &mut self.state);
        let detail = Paragraph::new(self.detail()).wrap(Wrap { trim: false }).block(Block::default().borders(Borders::ALL).title("Evidence"));
        f.render_widget(detail, cols[1]);
        let footer = if self.show_help { "j/k or arrows: move   Ctrl+F: search   ?: help   q: quit   Attribution is inferred unless marked observed" } else { "j/k move  Ctrl+F search  ? help  q quit" };
        f.render_widget(Paragraph::new(footer), outer[1]);
    }
}
