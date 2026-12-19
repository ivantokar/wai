//! Minimal Ratatui interface: changes list on the left, evidence detail on the right.
use crate::provenance::{Comparison, FileReport, HunkReport};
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Down,
    Up,
    Quit,
    Help,
    Other,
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
        App { cmp, rows, state, show_help: false }
    }

    /// Returns true when the app should exit.
    pub fn handle(&mut self, k: Key) -> bool {
        let n = self.rows.len();
        match k {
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

    pub fn draw(&mut self, f: &mut Frame) {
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
        let footer = if self.show_help { "j/k or arrows: move   ?: help   q: quit   Attribution is inferred unless marked observed" } else { "j/k move  ? help  q quit" };
        f.render_widget(Paragraph::new(footer), outer[1]);
    }
}
