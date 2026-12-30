# Changelog

Wai is pre-release. Versions below 0.1.0 may change behaviour between releases.

## 0.1.1

### Changed
- Evaluation protocol and an aggregate-only helper script for testers (`docs/evaluation/protocol.md`, `scripts/eval-aggregate.sh`).
- The terminal Sessions view keeps the 200 most recently active sessions in memory (`wai sessions` still lists all). The synthetic benchmark has fewer than 200 sessions, so no gain shows there; a test covers the selection.

## 0.1.0

### Added
- Bare `wai` opens the interactive view; first run in a checkout starts a guided setup (`wai init` runs the same). `wai tui` no longer exists.
- TUI views: Changes, Commits (history with evidence per commit) and Sessions; syntax highlighting; scrolling; jump from a change to its session (`s`); evidence graph for the commit on screen; refresh (`r`) and automatic pick-up of new agent evidence; collection status line; responsive layout and help overlay.
- Codex and Claude Code onboarding in the guided setup, with explicit consent for hooks and the Codex trust step explained.
- Shared design language for CLI output (colour on terminals only, plain text when piped).
- CHANGELOG, benchmarks and design notes.

### Changed
- Committed changes use `historical_candidate` instead of `current_attribution`, drop evidence reported after the commit, and say whether the event time was known.
- The release workflow has a gate (RustSec audit and tests) that must pass before anything is built.
- Inspection and graphs load a compact event set limited to evidence newer than the changed files' last commit (peak 674 to 269 MB on a 396k-event set, depending on baseline age); the session overview loads keys only.
- A call replayed by a forked session is no longer counted as corroboration (`same_call_replayed_in_another_session`).
- The design language and the Swift Prompt evaluation are in `docs/design-language.md` (Prompt not integrated: macOS-only Swift).

### Fixed
- `clear` and `remove` now leave no recoverable evidence text in the data files (previously old search-index segments kept it).
- Dependency advisories RUSTSEC-2026-0194/0195 (`quick-xml`), `lru` and `paste` removed from the tree; the remaining `bincode` unmaintained warning is documented.
- The TUI graph described the working tree even while a commit was open.

## 0.0.4
Bare `wai`, `wai init`, first-run guidance; Homebrew formula.

## 0.0.3
Search and graph performance (index high-water mark, bounded record reads); owner-only data files; reproducible benchmarks; Homebrew tap.

## 0.0.2 and earlier
Registration, history import for Codex and Claude Code, evidence-qualified changes, search (FTS5), evidence graph, project groups, hooks.
