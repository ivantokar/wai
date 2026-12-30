# Evidence graph (P1, issue #8, first slice)

`wai graph --file PATH [--hunk N] | --event KEY [--depth 1..4] [--json]`

**TUI:** in `wai` press `g` on a selected file or hunk (or `Ctrl+G` on a search result). The left list is the relation tree (each line shows kind, `Observed`/`Inferred`, rule); the right pane (`Claim`) explains the selected relation: stored direction, rule and method version, reasons, limitation, evidence keys, competing-candidate note, truncation reasons and gaps. `Enter` explores the node on the other side (a new level; sessions are hubs and cannot be explored), `Esc` goes back one level and finally to the view it came from with the original selection intact, `?` toggles help. Failures and unavailable graphs show a one-line notice instead of an error screen.

A **read-time** projection over retained events and the current Git comparison. Nothing is stored; the same evidence, scope and rules always give the same graph. Roots: a file (its hunks and recorded edit targets), one hunk of the current comparison (`--hunk` is 1-based), or a recorded event (a key prefix of at least 8 characters, printed by `wai search` as `event:...`).

## Relations that exist

| Kind | Stored direction | Status | Meaning and limit |
| --- | --- | --- | --- |
| `belongs_to` | event -> session, hunk -> file | observed | native membership / Git comparison; not causality |
| `completes` | request -> result | observed | same scoped native call id; not proof of exact file effects |
| `same_action` | observation <-> observation | observed | same scoped native id; distinct observations are kept |
| `targets` | edit request -> file | observed | intended target, not a successful change |
| `content_match` | hunk -> reported effect | observed | exact lines equal a provider-reported patch |
| `current_attribution` | hunk -> reported effect | **inferred** (CP-03, CP-07) | no independent before/after state or lineage is recorded |
| `historical_candidate` | hunk of an existing commit -> reported effect | **inferred** (CP-03) | only evidence not later than the commit is kept; an earlier timestamp plus equal patch text is compatibility, not proof of causality. The graph for an open commit is built from that commit's comparison. |
| `file_candidate` | file -> event | **inferred** (CP-04, CP-06, CP-08) | file-level only |
| `task_context` | action -> prompt | **inferred** (G-TC1) | nearest preceding user message in the same session; adjacency, not proof the prompt caused the action |

## Relations that are deliberately absent

No `verifies`, causal or `supersedes` edge is ever created. Timeline adjacency, being in the same session or group, file reads and successful commands never become edges (a test checks that a passing test command next to an edit does not appear at any depth). Traversal never changes a stored edge's direction or status: an inferred premise stays inferred however many hops away. When a change has no evidence the graph says `Unknown` and that missing edges are not evidence of no relationship.

## Bounds

Depth is clamped to 4 (default 2); at most 100 nodes, 200 edges and 25 relations per node. Sessions and files are leaves unless they are the root (so "same session" or "same file" never fans out). Hitting any bound is reported under `truncated:` with the reason; nothing implies completeness. Cycles terminate: each node is expanded once, repeats are shown as cross references. Competing candidates (several compatible actions for one hunk) are marked and none is preferred by time, order or provider.

## Not done yet

- TUI: no collapse of branches, no jump from a relation to the diff/session views, no no-color tuning beyond using text labels instead of colour.
- `paths(from, to)` and `affected(prompt)` as separate queries.

`wai graph --group NAME ...` runs the same query in every member checkout and prints one labeled, independent graph each (a member without the file or event reports that). No edge is ever created between repositories: a cross-repo link would need evidence that does not exist today.
- Superseded/reverted lineage, verification applicability (#9), historical state (#10): they need state evidence that is not captured.
- Pagination of high-degree nodes (they are truncated, with the count of hidden relations).
- No benchmarks; limits are the specification's proposed starting values, not tuned.
