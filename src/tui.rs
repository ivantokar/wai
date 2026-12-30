//! Minimal Ratatui interface: changes list on the left, evidence detail on the right.
use crate::git::Commit;
use crate::render::Turn;
use std::cell::RefCell;
use std::collections::HashMap;
use crate::provenance::{Comparison, FileReport, HunkReport};
use crate::graph::{self, Graph, Root};
use crate::search::{Hit, Page};
use crate::render::inline as safe;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, BorderType, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap};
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
    tab: Tab,
    commits: Vec<Commit>,
    commit_list: ListState,
    commit_loader: Option<CommitLoader>,
    turns: Vec<Turn>,
    turn_list: ListState,
    /// while a commit's changes are shown, the working-tree view is parked here
    saved: Option<Parked>,
    /// heading of the changes list (changes of the working tree, or of one commit)
    title: String,
    refresher: Option<Refresher>,
    /// vertical scroll of the evidence pane; reset whenever the selection changes
    scroll: u16,
    /// highlighted diff lines per (comparison, file, hunk): highlighting is the costly part of a redraw
    hl_cache: RefCell<HashMap<(String, usize), Vec<Line<'static>>>>,
    /// collection state shown at the right of the tab bar (live/history/paused, event count)
    status: String,
}

/// Everything the views show, recomputed after new agent evidence arrived or on request.
pub struct Refreshed {
    pub cmp: Comparison,
    pub commits: Vec<Commit>,
    pub turns: Vec<Turn>,
    pub status: String,
    pub new_events: usize,
}

/// `force == false`: cheap periodic check, returns Ok(None) when nothing new arrived.
/// `force == true`: always recompute (the `r` key). Errors are shown as a notice.
pub type Refresher = Box<dyn FnMut(bool) -> std::result::Result<Option<Refreshed>, String>>;

type Rows = Vec<(usize, Option<usize>)>;
type Parked = (Comparison, Rows, ListState);

/// The three top-level views, like lazygit's panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Changes,
    Commits,
    Sessions,
}

/// Computes the evidence-qualified changes of one commit. Errors are shown as a notice.
pub type CommitLoader = Box<dyn FnMut(&str) -> std::result::Result<Comparison, String>>;

/// Builds the graph for a root. Errors are shown as a notice, never panic.
/// It receives the comparison that is on screen (working tree or one commit), so the graph always
/// describes exactly what the user is looking at.
pub type Grapher = Box<dyn FnMut(&Comparison, Root) -> std::result::Result<Graph, String>>;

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
    /// next / previous top-level view
    Tab,
    BackTab,
    PageDown,
    PageUp,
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
        App { cmp, rows, state, show_help: false, mode: Mode::Changes, search: SearchState::default(), searcher: None, grapher: None, graphs: Vec::new(), notice: String::new(), graph_from: Mode::Changes, tab: Tab::Changes, commits: Vec::new(), commit_list: ListState::default(), commit_loader: None, turns: Vec::new(), turn_list: ListState::default(), saved: None, title: "Changes".into(), refresher: None, scroll: 0, hl_cache: RefCell::new(HashMap::new()), status: String::new() }
    }

    pub fn set_searcher(&mut self, s: Searcher) {
        self.searcher = Some(s);
    }

    pub fn set_grapher(&mut self, g: Grapher) {
        self.grapher = Some(g);
    }

    pub fn set_commits(&mut self, commits: Vec<Commit>, loader: CommitLoader) {
        self.commit_list.select(if commits.is_empty() { None } else { Some(0) });
        self.commits = commits;
        self.commit_loader = Some(loader);
    }

    pub fn set_turns(&mut self, turns: Vec<Turn>) {
        self.turn_list.select(if turns.is_empty() { None } else { Some(turns.len() - 1) });
        self.turns = turns;
    }

    pub fn set_refresher(&mut self, r: Refresher) {
        self.refresher = Some(r);
    }

    pub fn set_status(&mut self, s: String) {
        self.status = s;
    }

    /// Periodic hook for the event loop: picks up new agent evidence without disturbing a search,
    /// a graph or an open commit.
    pub fn tick(&mut self) {
        if self.mode == Mode::Changes && self.saved.is_none() {
            self.refresh(false);
        }
    }

    fn refresh(&mut self, force: bool) {
        let Some(r) = self.refresher.as_mut() else { return };
        match r(force) {
            Ok(Some(x)) => {
                let keep = self.state.selected().unwrap_or(0);
                let (cmp_slot, rows_slot, state_slot) = match self.saved.as_mut() {
                    Some((c, r, st)) => (c, r, st),
                    None => (&mut self.cmp, &mut self.rows, &mut self.state),
                };
                *rows_slot = Self::rows_of(&x.cmp);
                *cmp_slot = x.cmp;
                let n = rows_slot.len();
                state_slot.select(if n == 0 { None } else { Some(keep.min(n - 1)) });
                if !self.commits.is_empty() || !x.commits.is_empty() {
                    let sel = self.commit_list.selected().unwrap_or(0);
                    self.commits = x.commits;
                    self.commit_list.select(if self.commits.is_empty() { None } else { Some(sel.min(self.commits.len() - 1)) });
                }
                let at_end = self.turn_list.selected().is_none_or(|i| i + 1 >= self.turns.len());
                self.turns = x.turns;
                if at_end {
                    self.turn_list.select(if self.turns.is_empty() { None } else { Some(self.turns.len() - 1) });
                }
                self.status = x.status;
                if force || x.new_events > 0 {
                    self.notice = if x.new_events > 0 { format!("{} new event(s) collected", x.new_events) } else { "up to date".into() };
                }
            }
            Ok(None) => {}
            Err(e) => self.notice = format!("refresh failed: {e}"),
        }
    }

    pub fn notify(&mut self, msg: String) {
        self.notice = msg;
    }

    pub fn tab(&self) -> Tab {
        self.tab
    }

    fn rows_of(cmp: &Comparison) -> Vec<(usize, Option<usize>)> {
        let mut rows = Vec::new();
        for (i, f) in cmp.files.iter().enumerate() {
            rows.push((i, None));
            for h in 0..f.hunks.len() {
                rows.push((i, Some(h)));
            }
        }
        rows
    }

    /// Show one commit's changes in the changes view, parking the working-tree view.
    fn enter_commit(&mut self) {
        let Some(c) = self.commit_list.selected().and_then(|i| self.commits.get(i)).cloned() else { return };
        let Some(loader) = self.commit_loader.as_mut() else {
            self.notice = "history is not available here".into();
            return;
        };
        match loader(&c.sha) {
            Ok(cmp) => {
                let rows = Self::rows_of(&cmp);
                let mut state = ListState::default();
                if !rows.is_empty() {
                    state.select(Some(0));
                }
                let old = (std::mem::replace(&mut self.cmp, cmp), std::mem::replace(&mut self.rows, rows), std::mem::replace(&mut self.state, state));
                self.saved = Some(old);
                self.title = format!("Commit {}", &c.sha[..c.sha.len().min(8)]);
            }
            Err(e) => self.notice = format!("could not load commit: {e}"),
        }
    }

    fn leave_commit(&mut self) {
        if let Some((cmp, rows, state)) = self.saved.take() {
            self.cmp = cmp;
            self.rows = rows;
            self.state = state;
            self.title = "Changes".into();
        }
    }

    fn set_tab(&mut self, t: Tab) {
        self.leave_commit();
        self.tab = t;
    }

    fn cycle_tab(&mut self, step: i32) {
        let order = [Tab::Changes, Tab::Commits, Tab::Sessions];
        let i = order.iter().position(|t| *t == self.tab).unwrap_or(0) as i32;
        self.set_tab(order[(i + step).rem_euclid(3) as usize]);
    }

    fn move_in(list: &mut ListState, len: usize, down: bool) {
        if len == 0 {
            return;
        }
        let cur = list.selected().unwrap_or(0);
        list.select(Some(if down { (cur + 1).min(len - 1) } else { cur.saturating_sub(1) }));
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
        match grapher(&self.cmp, root) {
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
        if self.show_help && matches!(k, Key::Esc | Key::Char('?') | Key::Help) {
            self.show_help = false;
            return false;
        }
        if self.mode == Mode::Graph {
            return self.handle_graph(k);
        }
        if k == Key::Graph || (k == Key::Char('g') && self.mode == Mode::Changes) {
            if self.mode == Mode::Changes && self.tab != Tab::Changes && self.saved.is_none() {
                self.notice = "select a change first: open a commit with Enter, or use the Changes view".into();
            } else {
                self.open_graph();
            }
            return false;
        }
        if k == Key::Search {
            self.mode = if self.mode == Mode::Search { Mode::Changes } else { Mode::Search };
            return false;
        }
        if self.mode == Mode::Search {
            return self.handle_search(k);
        }
        match k {
            Key::Tab | Key::Char(']') => {
                self.cycle_tab(1);
                return false;
            }
            Key::BackTab | Key::Char('[') => {
                self.cycle_tab(-1);
                return false;
            }
            Key::Char('1') => {
                self.set_tab(Tab::Changes);
                return false;
            }
            Key::Char('2') => {
                self.set_tab(Tab::Commits);
                return false;
            }
            Key::Char('3') => {
                self.set_tab(Tab::Sessions);
                return false;
            }
            _ => {}
        }
        if k == Key::Char('r') {
            self.refresh(true);
            return false;
        }
        if k == Key::Char('/') {
            self.mode = Mode::Search;
            return false;
        }
        match (self.tab, self.saved.is_some()) {
            (Tab::Commits, false) => return self.handle_list(k, Tab::Commits),
            (Tab::Sessions, _) => return self.handle_list(k, Tab::Sessions),
            _ => {}
        }
        let n = self.rows.len();
        match k {
            Key::Esc if self.saved.is_some() => self.leave_commit(),
            Key::Esc | Key::Char('q') => return true,
            Key::Char('j') => return self.handle(Key::Down),
            Key::Char('k') => return self.handle(Key::Up),
            Key::Char('?') => self.show_help = !self.show_help,
            Key::Quit => return true,
            Key::Help => self.show_help = !self.show_help,
            Key::Down if n > 0 => {
                self.state.select(Some((self.state.selected().unwrap_or(0) + 1).min(n - 1)));
                self.scroll = 0;
            }
            Key::Up if n > 0 => {
                self.state.select(Some(self.state.selected().unwrap_or(0).saturating_sub(1)));
                self.scroll = 0;
            }
            Key::PageDown => self.scroll = self.scroll.saturating_add(10),
            Key::PageUp => self.scroll = self.scroll.saturating_sub(10),
            Key::Char('s') => self.open_session(),
            _ => {}
        }
        false
    }

    /// Keys of the commit list and the session list.
    fn handle_list(&mut self, k: Key, tab: Tab) -> bool {
        let len = if tab == Tab::Commits { self.commits.len() } else { self.turns.len() };
        match k {
            Key::Quit | Key::Char('q') => return true,
            Key::Esc if tab == Tab::Sessions && self.saved.is_some() => self.tab = Tab::Commits,
            Key::Esc => self.set_tab(Tab::Changes),
            Key::Help | Key::Char('?') => self.show_help = !self.show_help,
            Key::Down | Key::Char('j') => Self::move_in(if tab == Tab::Commits { &mut self.commit_list } else { &mut self.turn_list }, len, true),
            Key::Up | Key::Char('k') => Self::move_in(if tab == Tab::Commits { &mut self.commit_list } else { &mut self.turn_list }, len, false),
            Key::Enter if tab == Tab::Commits => self.enter_commit(),
            _ => {}
        }
        false
    }

    fn selected(&self) -> Option<(&FileReport, Option<&HunkReport>)> {
        let (fi, hi) = *self.rows.get(self.state.selected()?)?;
        let f = &self.cmp.files[fi];
        Some((f, hi.map(|h| &f.hunks[h])))
    }

    /// Event keys of the evidence behind what is selected (hunk claims, or file claims on a file row).
    fn selected_evidence_keys(&self) -> Vec<String> {
        let Some((f, h)) = self.selected() else { return Vec::new() };
        let claims: Vec<&crate::provenance::Claim> = match h {
            Some(h) if !h.claims.is_empty() => h.claims.iter().collect(),
            _ => f.file_claims.iter().collect(),
        };
        claims.iter().flat_map(|c| c.evidence.iter().map(|r| r.event_key.clone())).collect()
    }

    /// `s`: jump from a change to the session turn that holds its recorded evidence.
    fn open_session(&mut self) {
        let keys = self.selected_evidence_keys();
        if keys.is_empty() {
            self.notice = "no recorded session for this change: nothing in the retained evidence links to it".into();
            return;
        }
        match self.turns.iter().rposition(|t| t.keys.iter().any(|k| keys.contains(k))) {
            Some(i) => {
                self.turn_list.select(Some(i));
                self.tab = Tab::Sessions;
            }
            None => self.notice = "the evidence exists but its session turn is not in the loaded history".into(),
        }
    }

    fn diff_lines(&self, f: &FileReport, hi: usize, h: &HunkReport) -> Vec<Line<'static>> {
        let key = (format!("{}|{}", self.cmp.id, f.path), hi);
        if let Some(v) = self.hl_cache.borrow().get(&key) {
            return v.clone();
        }
        let clean = |v: &[String]| v.iter().map(|l| safe(l)).collect::<Vec<String>>();
        let mut out = crate::highlight::lines(&f.path, &clean(&h.block.removed), '-', theme::ERR);
        out.extend(crate::highlight::lines(&f.path, &clean(&h.block.added), '+', theme::OK));
        let mut cache = self.hl_cache.borrow_mut();
        if cache.len() > 256 {
            cache.clear();
        }
        cache.insert(key, out.clone());
        out
    }

    fn claim_lines(lines: &mut Vec<Line<'static>>, heading: &str, claims: &[&crate::provenance::Claim]) {
        if claims.is_empty() {
            return;
        }
        lines.push(Line::from(""));
        lines.push(Line::styled(heading.to_string(), Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD)));
        for c in claims {
            lines.push(Line::from(""));
            lines.push(Line::from(vec![
                Span::styled(format!("{} ", status_glyph(c.status)), Style::new().fg(status_colour(c.status))),
                Span::styled(c.claim.to_string(), Style::new().add_modifier(Modifier::BOLD)),
                Span::styled(format!("  {} · {}", c.status, c.rule), Style::new().fg(status_colour(c.status))),
            ]));
            lines.push(Line::styled(format!("  why     {}", c.reasons.join(", ")), Style::new().fg(theme::DIM)));
            for r in &c.evidence {
                lines.push(Line::styled(format!("  source  {} {} {}", r.provider, r.kind, safe(&r.native_id)), Style::new().fg(theme::DIM)));
            }
            if let Some(p) = &c.prompt {
                lines.push(Line::from(format!("  prompt  {}", safe(p.lines().next().unwrap_or("")))));
            }
        }
    }

    fn detail(&self) -> Text<'static> {
        let mut lines: Vec<Line> = Vec::new();
        let Some((f, h)) = self.selected() else {
            return Text::from(vec![
                Line::from(""),
                Line::styled(if self.saved.is_some() { "  This commit changes no files." } else { "  No changes in this checkout." }, Style::new().fg(theme::DIM)),
                Line::from(""),
                Line::styled("  Make an edit, or press Tab to browse Commits and Sessions.", Style::new().fg(theme::DIM)),
            ]);
        };
        lines.push(Line::from(vec![Span::styled(safe(&f.path), Style::new().add_modifier(Modifier::BOLD)), Span::styled(format!("  {}", side_word(f.side)), Style::new().fg(theme::DIM))]));
        if let Some(u) = f.unsupported {
            lines.push(Line::styled(format!("unsupported comparison: {u}"), Style::new().fg(theme::WARN)));
        }
        let claims = match h {
            Some(h) => {
                let hi = self.rows.get(self.state.selected().unwrap_or(0)).and_then(|r| r.1).unwrap_or(0);
                lines.push(Line::styled(format!("@@ old line {}   -{} +{}", h.block.old_pos, h.block.removed.len(), h.block.added.len()), Style::new().fg(theme::ACCENT)));
                lines.extend(self.diff_lines(f, hi, h));
                if h.unknown {
                    lines.push(Line::from(""));
                    lines.push(Line::styled("○ Unknown", Style::new().fg(theme::WARN).add_modifier(Modifier::BOLD)));
                    lines.push(Line::styled("No recorded agent action matches this change. Likely reasons: it was made by hand or by another tool; the session is not in Claude Code / Codex local history; or the agent's recorded patch no longer matches what is on disk. History from before Wai was set up is imported, so install time alone is not the reason.", Style::new().fg(theme::DIM)));
                }
                h.claims.iter().collect::<Vec<_>>()
            }
            None => f.file_claims.iter().collect(),
        };
        let heading = if h.is_some() { "── Evidence ──" } else { "── File context ──" };
        Self::claim_lines(&mut lines, heading, &claims);
        if let (Some(h), false) = (h, f.file_claims.is_empty()) {
            if h.claims.is_empty() {
                let fc: Vec<&crate::provenance::Claim> = f.file_claims.iter().collect();
                Self::claim_lines(&mut lines, "── File context (not tied to this hunk) ──", &fc);
            }
        }
        if !self.selected_evidence_keys().is_empty() {
            lines.push(Line::from(""));
            lines.push(Line::styled("  s  open this in its session     g  evidence graph", Style::new().fg(theme::DIM)));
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
        let input = Paragraph::new(format!(" {}_", safe(&self.search.input))).block(panel("Search", true));
        f.render_widget(input, outer[0]);
        let cols = Layout::default().direction(Direction::Horizontal).constraints([Constraint::Percentage(45), Constraint::Percentage(55)]).split(outer[1]);
        let items: Vec<ListItem> = self
            .search
            .hits
            .iter()
            .map(|h| ListItem::new(format!("[{}] {}", h.field, safe(&h.snippet.replace(['\n', '\r', '\t'], " ")))))
            .collect();
        let list = List::new(items).block(panel("Results", false)).highlight_style(Style::new().bg(Color::Indexed(238)).add_modifier(Modifier::BOLD)).highlight_symbol("▌");
        f.render_stateful_widget(list, cols[0], &mut self.search.list);
        let detail = Paragraph::new(self.search_detail()).wrap(Wrap { trim: false }).block(panel("Source", false));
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
        let list = List::new(items).block(panel(&title, true)).highlight_style(Style::new().bg(Color::Indexed(238)).add_modifier(Modifier::BOLD)).highlight_symbol("▌");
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
        let detail = Paragraph::new(Text::from(lines)).wrap(Wrap { trim: false }).block(panel("Claim", false));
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
            self.draw_graph(f);
        } else if self.mode == Mode::Search {
            self.draw_search(f);
        } else {
            self.draw_main(f);
        }
        if self.show_help {
            self.draw_help(f);
        }
    }

    /// Wide terminals get side-by-side panes, narrow ones stack them.
    fn split(area: Rect) -> std::rc::Rc<[Rect]> {
        if area.width < 100 {
            Layout::default().direction(Direction::Vertical).constraints([Constraint::Percentage(45), Constraint::Percentage(55)]).split(area)
        } else {
            Layout::default().direction(Direction::Horizontal).constraints([Constraint::Percentage(40), Constraint::Percentage(60)]).split(area)
        }
    }

    fn draw_main(&mut self, f: &mut Frame) {
        let rows3 = Layout::default().direction(Direction::Vertical).constraints([Constraint::Length(1), Constraint::Min(3), Constraint::Length(1)]).split(f.area());
        f.render_widget(Paragraph::new(self.tab_bar()), rows3[0]);
        f.render_widget(Paragraph::new(Line::styled(safe(&self.status), Style::new().fg(theme::DIM))).alignment(ratatui::layout::Alignment::Right), rows3[0]);
        let cols = Self::split(rows3[1]);
        match (self.tab, self.saved.is_some()) {
            (Tab::Commits, false) => self.draw_commits(f, &cols),
            (Tab::Sessions, _) => self.draw_sessions(f, &cols),
            _ => self.draw_changes(f, &cols),
        }
        let hints: &[(&str, &str)] = match (self.tab, self.saved.is_some()) {
            (Tab::Commits, false) => &[("j/k", "move"), ("Enter", "open commit"), ("Tab", "view"), ("/", "search"), ("r", "refresh"), ("?", "help"), ("q", "quit")],
            (Tab::Sessions, _) => &[("j/k", "move"), ("Tab", "view"), ("/", "search"), ("r", "refresh"), ("?", "help"), ("q", "quit")],
            _ => &[("j/k", "move"), ("PgUp/PgDn", "scroll"), ("s", "session"), ("g", "graph"), ("Tab", "view"), ("/", "search"), ("r", "refresh"), ("?", "help"), ("q", "quit")],
        };
        self.draw_footer(f, rows3[2], hints);
    }

    fn draw_footer(&self, f: &mut Frame, area: Rect, hints: &[(&str, &str)]) {
        if !self.notice.is_empty() {
            f.render_widget(Paragraph::new(Line::from(vec![Span::styled(" ▌ ", Style::new().fg(theme::ACCENT)), Span::raw(safe(&self.notice))])), area);
            return;
        }
        let mut spans: Vec<Span<'static>> = vec![Span::raw(" ")];
        for (i, (k, v)) in hints.iter().enumerate() {
            if i > 0 {
                spans.push(Span::styled("  ", Style::new().fg(theme::DIM)));
            }
            spans.push(Span::styled(k.to_string(), Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD)));
            spans.push(Span::styled(format!(" {v}"), Style::new().fg(theme::DIM)));
        }
        f.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    fn draw_help(&self, f: &mut Frame) {
        let rows: &[(&str, &str)] = &[
            ("Tab, Shift+Tab, 1 2 3", "switch view: Changes / Commits / Sessions"),
            ("j k, Up Down", "move"),
            ("PgUp PgDn", "scroll the evidence pane"),
            ("Enter", "open the selected commit, or explore a graph node"),
            ("s", "open the selected change in its recorded session"),
            ("g", "evidence graph for the selection"),
            ("/  or  Ctrl+F", "search retained evidence"),
            ("r", "refresh now (new agent evidence is picked up automatically)"),
            ("Esc", "back one level; leaves the app at the top"),
            ("q, Ctrl+C", "quit"),
        ];
        let mut lines = vec![Line::from("")];
        for (k, v) in rows {
            lines.push(Line::from(vec![Span::styled(format!("  {k:<24}"), Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD)), Span::raw(format!("{v}  "))]));
        }
        lines.push(Line::from(""));
        lines.push(Line::styled("  inferred = documented association, never proof of causality", Style::new().fg(theme::DIM)));
        lines.push(Line::styled("  unknown  = no recorded action matches", Style::new().fg(theme::DIM)));
        lines.push(Line::styled("  Press ? or Esc to close", Style::new().fg(theme::DIM)));
        let w = 78.min(f.area().width);
        let h = (lines.len() as u16 + 2).min(f.area().height);
        let area = Rect { x: f.area().x + f.area().width.saturating_sub(w) / 2, y: f.area().y + f.area().height.saturating_sub(h) / 2, width: w, height: h };
        f.render_widget(Clear, area);
        f.render_widget(Paragraph::new(Text::from(lines)).block(panel("Keys", true)), area);
    }

    fn tab_bar(&self) -> Line<'static> {
        let mut spans: Vec<Span<'static>> = vec![Span::styled(" wai", Style::new().add_modifier(Modifier::BOLD)), Span::styled("_  ", Style::new().fg(theme::ACCENT)), Span::styled("│ ", Style::new().fg(theme::DIM))];
        for (i, (t, name)) in [(Tab::Changes, "Changes"), (Tab::Commits, "Commits"), (Tab::Sessions, "Sessions")].into_iter().enumerate() {
            let style = if t == self.tab { Style::new().fg(Color::Black).bg(theme::ACCENT).add_modifier(Modifier::BOLD) } else { Style::new().fg(theme::DIM) };
            spans.push(Span::styled(format!(" {} {name} ", i + 1), style));
            spans.push(Span::raw(" "));
        }
        Line::from(spans)
    }

    fn draw_changes(&mut self, f: &mut Frame, cols: &[Rect]) {
        let items: Vec<ListItem> = self
            .rows
            .iter()
            .map(|(fi, hi)| {
                let file = &self.cmp.files[*fi];
                match hi {
                    None => ListItem::new(Line::from(vec![Span::styled(safe(&file.path), Style::new().add_modifier(Modifier::BOLD)), Span::styled(format!("  {}", side_word(file.side)), Style::new().fg(theme::DIM)), Span::styled(if file.file_claims.is_empty() { String::new() } else { "  ◐ file context".to_string() }, Style::new().fg(theme::WARN))])),
                    Some(h) => {
                        let hunk = &file.hunks[*h];
                        let (word, colour, glyph) = hunk_tag(hunk);
                        ListItem::new(Line::from(vec![
                            Span::raw("   "),
                            Span::styled(format!("{glyph} "), Style::new().fg(colour)),
                            Span::raw(format!("@{}  ", hunk.block.old_pos)),
                            Span::styled(format!("-{} +{}", hunk.block.removed.len(), hunk.block.added.len()), Style::new().fg(theme::DIM)),
                            Span::styled(format!("  {word}"), Style::new().fg(colour)),
                        ]))
                    }
                }
            })
            .collect();
        let list = List::new(items).block(panel(&self.title, true)).highlight_style(Style::new().bg(Color::Indexed(238)).add_modifier(Modifier::BOLD)).highlight_symbol("▌");
        f.render_stateful_widget(list, cols[0], &mut self.state);
        let text = self.detail();
        let total = text.lines.len() as u16;
        self.scroll = self.scroll.min(total.saturating_sub(1));
        let title = if total > cols[1].height.saturating_sub(2) { format!("Evidence · {}/{}", self.scroll + 1, total) } else { "Evidence".to_string() };
        f.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }).scroll((self.scroll, 0)).block(panel(&title, false)), cols[1]);
    }

    fn draw_commits(&mut self, f: &mut Frame, cols: &[Rect]) {
        let items: Vec<ListItem> = self
            .commits
            .iter()
            .map(|c| ListItem::new(Line::from(vec![Span::styled(format!("{} ", &c.sha[..c.sha.len().min(7)]), Style::new().fg(theme::WARN)), Span::raw(safe(&c.subject))])))
            .collect();
        let list = List::new(items).block(panel("Commits", true)).highlight_style(Style::new().bg(Color::Indexed(238)).add_modifier(Modifier::BOLD)).highlight_symbol("▌");
        f.render_stateful_widget(list, cols[0], &mut self.commit_list);
        let text = match self.commit_list.selected().and_then(|i| self.commits.get(i)) {
            Some(c) => Text::from(vec![
                Line::styled(safe(&c.subject), Style::new().add_modifier(Modifier::BOLD)),
                Line::from(""),
                Line::from(vec![Span::styled("commit  ", Style::new().fg(theme::DIM)), Span::raw(safe(&c.sha))]),
                Line::from(vec![Span::styled("author  ", Style::new().fg(theme::DIM)), Span::raw(safe(&c.author))]),
                Line::from(vec![Span::styled("date    ", Style::new().fg(theme::DIM)), Span::raw(safe(&c.date))]),
                Line::from(""),
                Line::styled("Enter shows this commit's changes with their evidence. Evidence reported after the commit was made is never attached to it.", Style::new().fg(theme::DIM)),
            ]),
            None => Text::from(vec![Line::from(""), Line::styled("  No commits in this checkout yet.", Style::new().fg(theme::DIM))]),
        };
        f.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }).block(panel("Commit", false)), cols[1]);
    }

    fn draw_sessions(&mut self, f: &mut Frame, cols: &[Rect]) {
        let items: Vec<ListItem> = self.turns.iter().map(|t| ListItem::new(safe(&t.title))).collect();
        let list = List::new(items).block(panel("Sessions · prompts", true)).highlight_style(Style::new().bg(Color::Indexed(238)).add_modifier(Modifier::BOLD)).highlight_symbol("▌");
        f.render_stateful_widget(list, cols[0], &mut self.turn_list);
        let text = match self.turn_list.selected().and_then(|i| self.turns.get(i)) {
            Some(t) => Text::from(t.lines.iter().map(|l| styled_session_line(&safe(l))).collect::<Vec<_>>()),
            None => Text::from(vec![Line::from(""), Line::styled("  No recorded agent sessions for this checkout yet.", Style::new().fg(theme::DIM)), Line::styled("  New sessions are picked up automatically once live capture is on; press r to refresh.", Style::new().fg(theme::DIM))]),
        };
        f.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }).block(panel("What the agent did", false)), cols[1]);
    }
}

mod theme {
    use ratatui::style::Color;
    pub const ACCENT: Color = Color::Cyan;
    pub const DIM: Color = Color::DarkGray;
    pub const OK: Color = Color::Green;
    pub const WARN: Color = Color::Yellow;
    pub const ERR: Color = Color::Red;
}

/// Rounded panel; the focused one carries the accent colour.
fn panel(title: &str, focused: bool) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(if focused { theme::ACCENT } else { theme::DIM }))
        .title(Line::from(vec![Span::raw(" "), Span::styled(title.to_string(), Style::new().add_modifier(Modifier::BOLD)), Span::raw(" ")]))
}

fn side_word(s: crate::provenance::Side) -> &'static str {
    use crate::provenance::Side;
    match s {
        Side::Staged => "staged",
        Side::Unstaged => "unstaged",
        Side::Untracked => "untracked",
        Side::Committed => "committed",
    }
}

fn status_glyph(status: &str) -> &'static str {
    match status {
        "observed" => "●",
        "inferred" => "◐",
        _ => "○",
    }
}

fn status_colour(status: &str) -> Color {
    match status {
        "observed" => theme::OK,
        "inferred" => theme::WARN,
        _ => theme::DIM,
    }
}

/// (label, colour, glyph) for a hunk row.
fn hunk_tag(h: &HunkReport) -> (&'static str, Color, &'static str) {
    if let Some(c) = h.claims.iter().find(|c| c.claim == "current_attribution") {
        return (c.status, status_colour(c.status), status_glyph(c.status));
    }
    if h.unknown {
        ("unknown", theme::DIM, "○")
    } else {
        ("candidate", theme::WARN, "◐")
    }
}

fn styled_session_line(l: &str) -> Line<'static> {
    let (head, rest) = l.split_once(": ").unwrap_or(("", l));
    let colour = match head {
        "prompt" => theme::ACCENT,
        "agent" => Color::Magenta,
        "edit requested" | "edit result reported" => theme::WARN,
        h if h.starts_with("command exit 0") => theme::OK,
        h if h.starts_with("command exit") || h.starts_with("tool") => theme::ERR,
        _ => theme::DIM,
    };
    if head.is_empty() {
        Line::from(l.to_string())
    } else {
        Line::from(vec![Span::styled(format!("{head}  "), Style::new().fg(colour).add_modifier(Modifier::BOLD)), Span::raw(rest.to_string())])
    }
}
