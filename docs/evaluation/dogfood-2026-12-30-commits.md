# Dogfood: evidence coverage of existing commits (2026-12-30)

**Not an accuracy estimate.** One maintainer, one machine, repositories that were largely built with the agents being measured, no ground truth about who wrote what. The numbers show what Wai can and cannot link today; they do not say how often a link is *correct*.

Method: `cargo run --release --example commit_coverage -- <checkout> 60` (read-only) over the latest commits of three registered checkouts, after importing local Claude Code and Codex history. Each commit is inspected with `inspect_commit` (evidence not later than the commit, labelled `historical_candidate`).

| checkout | commits | files | hunks | hunks with a historical_candidate | hunks unknown | files with file-level context |
| --- | --- | --- | --- | --- | --- | --- |
| wai | 60 | 237 | 740 | 1 | 739 | 227 |
| xmap.nvim | 44 | 348 | 2,099 | 3 | 2,096 | 111 |
| tokrlcanvaskit | 2 | 143 | 154 | 0 | 154 | 7 |

## What this says

- **Hunk-level attribution is almost never available** (4 of 2,993 hunks). This matches the earlier working-tree experiment (0 of 132). Exact-lines matching needs the agent's reported patch to survive unchanged into the commit; most commits combine several edits, shell-written changes, or later modifications.
- **File-level context is common where agents worked** (227 of 237 files in `wai`): the file is mentioned by recorded edit requests or shell commands. This is the useful signal: changed file or commit, then related sessions, then the prompt and actions. The TUI therefore shows `file context` on file rows and opens the session with `s`.
- **tokrlcanvaskit has almost no evidence** (7 of 143 files): its history is not in Claude Code or Codex local history, so everything is `unknown`, which is the correct answer.

## Limits

Counts do not distinguish a correct from an incorrect candidate. A reviewer has to judge each link; that judgement is the real-developer evaluation in #27, which is not done. Timestamps rule evidence out but never prove causality.
