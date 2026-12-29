//! Syntax highlighting for diff lines (bat's syntax set via `two-face`, pure Rust, no network, no external tools).
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use std::sync::OnceLock;
use syntect::easy::HighlightLines;
use syntect::highlighting::{Theme, FontStyle};
use syntect::parsing::SyntaxSet;
use two_face::theme::EmbeddedThemeName;

/// Highlighting is bounded so a huge generated hunk or a minified line cannot stall a redraw.
const MAX_LINES: usize = 300;
const MAX_LINE_CHARS: usize = 1_000;

fn assets() -> &'static (SyntaxSet, Theme) {
    static A: OnceLock<(SyntaxSet, Theme)> = OnceLock::new();
    A.get_or_init(|| (two_face::syntax::extra_newlines(), two_face::theme::extra().get(EmbeddedThemeName::OneHalfDark).clone()))
}

/// One display line per input line: a coloured `prefix` ('+' or '-') followed by the code, highlighted
/// by the language of `path`. Unknown languages and oversized input fall back to the plain prefix colour.
pub fn lines(path: &str, texts: &[String], prefix: char, plain: Color) -> Vec<Line<'static>> {
    let plain_line = |t: &str| Line::styled(format!("{prefix}{t}"), Style::new().fg(plain));
    let (set, theme) = assets();
    let ext = path.rsplit('.').next().filter(|e| *e != path).unwrap_or("");
    let name = path.rsplit('/').next().unwrap_or(path);
    let syntax = set.find_syntax_by_extension(ext).or_else(|| set.find_syntax_by_extension(name));
    let Some(syntax) = syntax else { return texts.iter().map(|t| plain_line(t)).collect() };
    let mut h = HighlightLines::new(syntax, theme);
    texts
        .iter()
        .enumerate()
        .map(|(i, t)| {
            if i >= MAX_LINES || t.chars().count() > MAX_LINE_CHARS {
                return plain_line(t);
            }
            let src = format!("{t}\n");
            match h.highlight_line(&src, set) {
                Ok(parts) => {
                    let mut spans = vec![Span::styled(prefix.to_string(), Style::new().fg(plain))];
                    for (st, piece) in parts {
                        let piece = piece.trim_end_matches('\n');
                        if piece.is_empty() {
                            continue;
                        }
                        let mut style = Style::new().fg(Color::Rgb(st.foreground.r, st.foreground.g, st.foreground.b));
                        if st.font_style.contains(FontStyle::BOLD) {
                            style = style.add_modifier(ratatui::style::Modifier::BOLD);
                        }
                        if st.font_style.contains(FontStyle::ITALIC) {
                            style = style.add_modifier(ratatui::style::Modifier::ITALIC);
                        }
                        spans.push(Span::styled(piece.to_string(), style));
                    }
                    Line::from(spans)
                }
                Err(_) => plain_line(t),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coloured(l: &Line) -> usize {
        l.spans.iter().filter(|s| matches!(s.style.fg, Some(Color::Rgb(..)))).count()
    }

    #[test]
    fn many_languages_are_recognised_and_unknown_ones_fall_back() {
        for (path, code) in [
            ("a.swift", "func add(_ a: Int) -> Int { return a }"),
            ("a.rs", "fn main() { let x = 1; }"),
            ("a.ts", "const x: number = 1;"),
            ("a.py", "def f(x):\n    return x"),
            ("a.go", "func main() {}"),
            ("a.toml", "[a]\nb = 1"),
            ("Makefile", "all:\n\techo hi"),
        ] {
            let out = lines(path, &[code.lines().next().unwrap().to_string()], '+', Color::Green);
            assert!(coloured(&out[0]) > 1, "{path} should be syntax coloured: {:?}", out[0]);
        }
        let out = lines("notes.unknownext", &["hello".into()], '-', Color::Red);
        assert_eq!(out[0].spans.len(), 1, "plain fallback keeps one prefix-coloured span");
    }

    #[test]
    fn oversized_input_is_not_highlighted() {
        let long = "x".repeat(MAX_LINE_CHARS + 1);
        let out = lines("a.rs", &[long], '+', Color::Green);
        assert_eq!(out[0].spans.len(), 1);
    }
}
