# Evidence graph (P1, issue #8, first slice)

`wai graph --file PATH [--hunk N] | --event KEY [--depth 1..4] [--json]`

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
| `file_candidate` | file -> event | **inferred** (CP-04, CP-06, CP-08) | file-level only |
| `task_context` | action -> prompt | **inferred** (G-TC1) | nearest preceding user message in the same session; adjacency, not proof the prompt caused the action |

## Relations that are deliberately absent

No `verifies`, causal or `supersedes` edge is ever created. Timeline adjacency, being in the same session or group, file reads and successful commands never become edges (a test checks that a passing test command next to an edit does not appear at any depth). Traversal never changes a stored edge's direction or status: an inferred premise stays inferred however many hops away. When a change has no evidence the graph says `Unknown` and that missing edges are not evidence of no relationship.

## Bounds

Depth is clamped to 4 (default 2); at most 100 nodes, 200 edges and 25 relations per node. Sessions and files are leaves unless they are the root (so "same session" or "same file" never fans out). Hitting any bound is reported under `truncated:` with the reason; nothing implies completeness. Cycles terminate: each node is expanded once, repeats are shown as cross references. Competing candidates (several compatible actions for one hunk) are marked and none is preferred by time, order or provider.

## Not done yet

- TUI graph view (`g`, expand/collapse, Context inspector) and the NOTE in #8 about Esc returning to the selection.
- `paths(from, to)`, `affected(prompt)` as separate queries, group-wide graphs.
- Superseded/reverted lineage, verification applicability (#9), historical state (#10): they need state evidence that is not captured.
- Pagination of high-degree nodes (they are truncated, with the count of hidden relations).
- No benchmarks; limits are the specification's proposed starting values, not tuned.
