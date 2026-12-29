# Historical search (P1, issue #10 section 6)

`wai search TERMS... [--group NAME] [--provider P] [--session ID] [--file PATH] [--kind prompt|agent|command|path|patch] [--from DATE] [--to DATE] [--limit N] [--offset N] [--reindex] [--json]`

- **Scope:** the current registered checkout, or an explicit `--group`. There is no implicit search of the whole database; outside a registered checkout the command fails.
- **What is searchable:** only events already stored (and already redacted): user prompts, agent statements, command text, edited file paths, reported patch text. Not raw payloads, not repository files, nothing from provider history.
- **Queries are literal.** Whitespace separates terms (all must match); `"quoted text"` is a phrase. `AND`, `OR`, `NEAR`, `col:x`, `*`, `-` and quotes are ordinary text, never FTS syntax. Text with no letter or digit is refused.
- **Matching** uses SQLite FTS5 (`unicode61`, diacritics folded). `foo_bar` and `src/lib.rs` are split at punctuation, so `foo` finds `foo_bar` and `"src lib rs"` finds the path. Exact identifier lookup is therefore a phrase or `--file` match, not a separate mode.
- **Ranking** is FTS5 `bm25` (lexical relevance only, not causal confidence) with a stable tie-break; pages concatenate to the full ordered result.
- **Time:** `--from/--to` filter on occurrence time (a bare end date covers that whole day). Events without a known time (all live hook captures) are excluded by a date filter and the count is reported.
- **Honesty markers:** an empty result says it is not proof that something never happened; `index incomplete` appears when retained events are not yet searchable; `more results: --offset N` appears when truncated.
- **Lifecycle:** the index is built incrementally on demand (never on the hook path), purged with `clear` / `remove` in the same transaction, never served for an event that no longer exists, and `--reindex` rebuilds it from retained events only.
- **Output safety:** excerpts are rendered with control characters neutralized (text) or escaped (JSON).

## Known limits

- Codex agent statements (`AgentMessage` items) are stored and searchable; Codex reasoning items are never stored. Events imported before 2026-12-29 lack the Codex session id until the history is cleared and re-imported.
- TUI: `Ctrl+F` in `wai tui` (or `wai search --tui TERMS`) opens a search screen for the current checkout: type, `Enter` runs, `Up/Down` select, `Esc` or `Ctrl+F` returns to the changes view with query and results kept. Filters, groups and pagination are CLI-only for now.
- Intent text of edit requests that never produced a reported effect is not indexed.
- Group search labels results with the checkout path; same paths in different members do not collide (tested).
- **Not measured.** One observation only, not a benchmark: on one developer's four repositories (9,012 events, debug build) the index held 3,805 documents (2.9 MB of text), the first indexing plus a query took about 0.6 s, a repeat query about 0.05 s, and a full rebuild of one repository about 0.3 s. No performance claim is made.
