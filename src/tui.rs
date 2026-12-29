//! Minimal Ratatui interface: changes list on the left, evidence detail on the right.
use crate::provenance::{Comparison, FileReport, HunkReport};
use crate::graph::{self, Graph, Root};
use crate::search::{Hit, Page};
use crate::render::inline as safe;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Color, Modifier, Style};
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
    grapher: Option<Grapher>,
    /// navigation stack of explored graphs; Esc pops one level
    graphs: Vec<GraphView>,
    /// one-line message shown in the footer until the next key
    notice: String,
    /// where Esc from the graph returns to
    graph_from: Mode,
}

/// Builds the graph for a root. Errors are shown as a notice, never panic.
pub type Grapher = Box<dyn FnMut(Root) -> std::result::Result<Graph, String>>;

struct GraphView {
    graph: Graph,
    rows: Vec<graph::Row>,
    list: ListState,
}

/// Runs one query for the TUI. Errors are shown in the status line, never panic.
pub type Searcher = Box<dyn FnMut(&str) -> std::result::Result<Page, String>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Changes,
    Search,
    Graph,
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
    /// open the evidence graph for the current selection (`g`, or Ctrl+G in search)
    Graph,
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
        App { cmp, rows, state, show_help: false, mode: Mode::Changes, search: SearchState::default(), searcher: None, grapher: None, graphs: Vec::new(), notice: String::new(), graph_from: Mode::Changes }
    }

    pub fn set_searcher(&mut self, s: Searcher) {
        self.searcher = Some(s);
    }

    pub fn set_grapher(&mut self, g: Grapher) {
        self.grapher = Some(g);
    }

    /// Root of the exploration for what is selected right now.
    fn current_root(&self) -> Option<Root> {
        match self.mode {
            Mode::Search => self.search.list.selected().and_then(|i| self.search.hits.get(i)).map(|h| Root::Event { key: h.event_key.clone() }),
            _ => {
                let (f, h) = self.selected()?;
                Some(match h {
                    Some(_) => Root::Hunk { path: f.path.clone(), index: self.rows.get(self.state.selected()?)?.1? },
                    None => Root::File { path: f.path.clone() },
                })
            }
        }
    }

    fn push_graph(&mut self, root: Root) {
        let Some(grapher) = self.grapher.as_mut() else {
            self.notice = "graph is not available here".into();
            return;
        };
        match grapher(root) {
            Ok(g) => {
                let rows = graph::rows(&g);
                let mut list = ListState::default();
                if !rows.is_empty() {
                    list.select(Some(0));
                }
                if self.graphs.is_empty() {
                    self.graph_from = self.mode;
                }
                self.graphs.push(GraphView { graph: g, rows, list });
                self.mode = Mode::Graph;
            }
            Err(e) => self.notice = format!("graph failed: {e}"),
        }
    }

    fn open_graph(&mut self) {
        match self.current_root() {
            Some(r) => self.push_graph(r),
            None => self.notice = "nothing selected to explore".into(),
        }
    }

    fn handle_graph(&mut self, k: Key) -> bool {
        let Some(v) = self.graphs.last_mut() else {
            self.mode = Mode::Changes;
            return false;
        };
        let n = v.rows.len();
        match k {
            Key::Quit => return true,
            Key::Esc | Key::Graph | Key::Char('g') => {
                self.graphs.pop();
                if self.graphs.is_empty() {
                    self.mode = self.graph_from;
                }
            }
            Key::Down | Key::Char('j') if n > 0 => v.list.select(Some((v.list.selected().unwrap_or(0) + 1).min(n - 1))),
            Key::Up | Key::Char('k') if n > 0 => v.list.select(Some(v.list.selected().unwrap_or(0).saturating_sub(1))),
            Key::Char('?') | Key::Help => self.show_help = !self.show_help,
            Key::Enter => {
                let next = v.list.selected().and_then(|i| v.rows.get(i)).and_then(|r| Root::from_node_id(&r.other));
                match next {
                    Some(r) => self.push_graph(r),
                    None => self.notice = "this node cannot be explored further (sessions are not expanded)".into(),
                }
            }
            _ => {}
        }
        false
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
        self.notice.clear();
        if self.mode == Mode::Graph {
            return self.handle_graph(k);
        }
        if k == Key::Graph || (k == Key::Char('g') && self.mode == Mode::Changes) {
            self.open_graph();
            return false;
        }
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
                    lines.push(Line::styled(format!("-{}", safe(l)), Style::new().fg(Color::Red)));
                }
                for l in &h.block.added {
                    lines.push(Line::styled(format!("+{}", safe(l)), Style::new().fg(Color::Green)));
                }
                if h.unknown {
                    lines.push(Line::from(""));
                    lines.push(Line::styled("Unknown: no supported evidence links this change to a recorded action.", Style::new().fg(Color::Yellow)));
                    lines.push(Line::styled("Wai only knows what a hook captured or what is in Claude Code / Codex history for this checkout. Edits made before Wai was set up, by other tools, or by hand have no evidence.", Style::new().fg(Color::DarkGray)));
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
        let footer = if self.show_help { "type to edit   Enter: search   Up/Down: results   Ctrl+G: graph of result   Esc or Ctrl+F: back to changes   Lexical match only" } else { "Enter search  Ctrl+G graph  Esc back" };
        let footer = if self.notice.is_empty() { footer.to_string() } else { safe(&self.notice) };
        f.render_widget(Paragraph::new(footer), outer[2]);
    }

    fn draw_graph(&mut self, f: &mut Frame) {
        let level = self.graphs.len();
        let Some(v) = self.graphs.last_mut() else { return };
        let outer = Layout::default().direction(Direction::Vertical).constraints([Constraint::Min(3), Constraint::Length(1)]).split(f.area());
        let cols = Layout::default().direction(Direction::Horizontal).constraints([Constraint::Percentage(55), Constraint::Percentage(45)]).split(outer[0]);
        let g = &v.graph;
        let items: Vec<ListItem> = v
            .rows
            .iter()
            .map(|r| {
                let e = &g.edges[r.edge];
                ListItem::new(format!(
                    "{}{} {} [{}; {}]{} {}{}",
                    "  ".repeat(r.indent),
                    if r.inverse { "<-" } else { "->" },
                    e.kind,
                    graph::status_word(e.status),
                    e.rule,
                    if e.competing { " competing" } else { "" },
                    safe(&graph::node_label(g, &r.other)),
                    if r.cross_ref { " (cross reference)" } else { "" }
                ))
            })
            .collect();
        let title = format!("Evidence graph  root: {}  depth {}  level {}", safe(&graph::node_label(g, &g.root)), g.depth, level);
        let list = List::new(items).block(Block::default().borders(Borders::ALL).title(title)).highlight_style(Style::new().add_modifier(Modifier::REVERSED));
        let g = &self.graphs.last().unwrap().graph;
        let mut lines: Vec<Line> = Vec::new();
        let sel = self.graphs.last().unwrap().list.selected().and_then(|i| self.graphs.last().unwrap().rows.get(i).cloned());
        match sel {
            Some(r) => {
                let e = &g.edges[r.edge];
                lines.push(Line::styled(format!("{} - {}", e.kind, graph::status_word(e.status)), Style::new().add_modifier(Modifier::BOLD)));
                lines.push(Line::from(format!("rule: {}   method: {}", safe(&e.rule), e.method)));
                lines.push(Line::from(format!("stored: {}", safe(&graph::node_label(g, &e.from)))));
                lines.push(Line::from(format!("     -> {}", safe(&graph::node_label(g, &e.to)))));
                if !e.reasons.is_empty() {
                    lines.push(Line::from(format!("why: {}", safe(&e.reasons.join(", ")))));
                }
                if let Some(l) = e.limitation {
                    lines.push(Line::from(format!("limit: {l}")));
                }
                if e.competing {
                    lines.push(Line::from("Competing candidate: other recorded actions fit the same change; none is preferred."));
                }
                for k in &e.evidence {
                    lines.push(Line::from(format!("evidence: {}", safe(&k[..k.len().min(16)]))));
                }
            }
            None => lines.push(Line::from("No relations found for this root.")),
        }
        lines.push(Line::from(""));
        for t in &g.truncated {
            lines.push(Line::from(format!("truncated: {}", safe(t))));
        }
        for gap in &g.gaps {
            lines.push(Line::from(format!("gap: {}", safe(gap))));
        }
        let detail = Paragraph::new(Text::from(lines)).wrap(Wrap { trim: false }).block(Block::default().borders(Borders::ALL).title("Claim"));
        f.render_stateful_widget(list, cols[0], &mut self.graphs.last_mut().unwrap().list);
        f.render_widget(detail, cols[1]);
        let footer = if self.show_help {
            "Up/Down move  Enter explore node  Esc back  Observed=direct support  Inferred=documented association, never causal"
        } else {
            "Enter explore  Esc back  ? help"
        };
        let footer = if self.notice.is_empty() { footer.to_string() } else { safe(&self.notice) };
        f.render_widget(Paragraph::new(footer), outer[1]);
    }

    pub fn draw(&mut self, f: &mut Frame) {
        if self.mode == Mode::Graph {
            return self.draw_graph(f);
        }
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
                    None => ListItem::new(Line::styled(format!("{} ({:?})", safe(&file.path), file.side), Style::new().add_modifier(Modifier::BOLD))),
                    Some(h) => {
                        let hunk = &file.hunks[*h];
                        let tag = hunk.claims.iter().find(|c| c.claim == "current_attribution").map_or(if hunk.unknown { "unknown" } else { "candidate" }, |c| c.status);
                        let colour = match tag { "unknown" => Color::DarkGray, "candidate" => Color::Yellow, _ => Color::Cyan };
                        ListItem::new(Line::from(vec![format!("  hunk @{} ", hunk.block.old_pos).into(), ratatui::text::Span::styled(format!("[{tag}]"), Style::new().fg(colour))]))
                    }
                }
            })
            .collect();
        let list = List::new(items).block(Block::default().borders(Borders::ALL).title("Changes")).highlight_style(Style::new().add_modifier(Modifier::REVERSED));
        f.render_stateful_widget(list, cols[0], &mut self.state);
        let detail = Paragraph::new(self.detail()).wrap(Wrap { trim: false }).block(Block::default().borders(Borders::ALL).title("Evidence"));
        f.render_widget(detail, cols[1]);
        let footer = if self.show_help { "j/k or arrows: move   g: evidence graph   Ctrl+F: search   ?: help   q: quit   Attribution is inferred unless marked observed" } else { "j/k move  g graph  Ctrl+F search  ? help  q quit" };
        let footer = if self.notice.is_empty() { footer.to_string() } else { safe(&self.notice) };
        f.render_widget(Paragraph::new(footer), outer[1]);
    }
}
