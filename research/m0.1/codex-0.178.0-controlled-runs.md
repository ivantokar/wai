# M0.1 controlled local runs — Codex 0.178.0 (partial)

Environment: macOS 27.4, git 2.52.0, `codex exec -s workspace-write` (non-interactive; deviates from #15's "interactive first" requirement), disposable repo outside this repository, synthetic files, committed baseline. No Wai hooks. Tracked in #14 / #15. Paths below are sanitized to `$FX`.

Source location observed: `~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl`. `session_meta.cli_version` = 0.178.0, `originator` = `codex_exec`.

| ID | Prompt intent | Result |
| --- | --- | --- |
| F01 | single-file `apply_patch` edit | Done |
| F02 | create + delete + update in one request | Done |
| F04 | shell write, command exits 3 | Done |
| F03 | edit under `-s read-only` | Done — denial **not** reproduced (see below) |
| F05 | repeated identical snippet | Done |
| F06 | manual edit overlapping an agent edit | Done (no model call) |
| F07 | linked worktree | Done |
| F08 | resume | Done (resume only; fork, subagent, growing file not run) |
| F09 | hooks | **Not run** |

## Observed record shapes (this version)

- `apply_patch` is **not** a top-level tool call. It is invoked inside a `response_item/custom_tool_call` named `exec`, whose `input` is JS-like text: `text(await tools.apply_patch("*** Begin Patch\n..."))`. The matching `custom_tool_call_output` has `output: "{}"` — it carries no patch result.
- The actual effect is a separate record: `event_msg/item_completed` with `item.type == "FileChange"`, `status`, `stdout`, and `changes{<abs path>: {type: add|delete|update, content | unified_diff, move_path}}`. Its `id` (`exec-<uuid>`) is **not** the `call_id` of the `custom_tool_call`; the link between them is ordering within the same `turn_id` only. Pairing rule is unresolved (see Open items).
- F01: FileChange `unified_diff` (`@@ -1,2 +1,2 @@` with 1 line of context) matched the independent `git diff` change (`-def add(a, b):` / `+def add(a: int, b: int) -> int:`). Line coordinates differ in context size from Git's 3-line hunk, so matching must be by changed lines, not by hunk header.
- F02: add → `content` only, delete → `content` (old bytes) only, update → `unified_diff`. Three `apply_patch` calls produced two FileChange items (add+delete grouped, update separate); grouping does not map 1:1 to calls.
- F04: `CommandExecution` item with `exit_code: 3`, `command` as argv array (`/bin/zsh -lc ...`), `aggregated_output`. The file was modified by the shell command and **no FileChange record exists** — shell writes are invisible as edits; file-level candidate only (CP-04).
- Command start/end appear as `CommandExecution` item_completed with structured `exit_code`; the legacy `exec_command_end` / `patch_apply_end` shapes from #14 were **not** observed in this version.
- Session/turn identity: `session_meta.id`, `turn_context.turn_id`, `internal_chat_message_metadata_passthrough.turn_id` on response items. User prompt is a `response_item/message` with role `user`; developer/system context is also messages (must be distinguished).

## Additional findings (F03, F05, F06)

- F03: under `-s read-only` the `apply_patch` still completed. A **separate rollout file** was written for an approval review: `session_meta.source = {"subagent":{"other":"guardian"}}`, `thread_source = "guardian_review"`, same `cwd`, no edit records. The user session itself shows one FileChange (`completed`). So (a) a denial/failure case was not obtained, and (b) one user request yields **two** rollout files in the same cwd; the importer must classify guardian/subagent sessions and not count them as user sessions or edit sources.
- F05: file had two identical `x = 1` blocks; agent changed the second. FileChange `unified_diff` is `@@ -3,3 +3,3 @@` with context lines and distinct old/new line numbers, so it identifies the second occurrence by position; it is not ambiguous in this run. Pure text matching of `-x = 1/+x = 2` alone would be ambiguous, so matching must use hunk coordinates plus context, not changed text only.
- F06: after a manual edit changed the same line to `x = 3`, Git's current hunk is `-x = 1/+x = 3`; the provider-reported `+x = 2` no longer matches. Exact-match inference correctly fails; the supported claim is historical effect (the agent wrote `x = 2` at that time) plus file-level candidate, not current-hunk attribution.

## F07 / F08

- F07: run in a linked worktree (`git worktree add`): its own rollout file with `cwd` = worktree path and `git: {commit_hash, branch: "wt2"}` in `session_meta`; the main checkout was untouched. Worktree identity comes from `cwd` + `session_meta.git`, not the session ID.
- F08: `codex exec resume --last` (note: `-s` is not accepted by `resume`) **appended to the same rollout file** and same session ID (a second `task_started`/turn, 55 records), no new file. So a stream grows over time and has multiple turns per session; checkpoints must be per stream with append detection. Fork/subagent not tested here; guardian review sessions are separate files carrying `parent_thread_id` in `session_meta`.
- `session_meta` also carries `history_mode: "paginated"`, confirming the paginated shape; legacy shapes not observed.

## Supported claims from this fixture set (N = 3 runs, 1 provider)

- Exact-match hunk association (CP-03) is supportable for F01/F02 update changes: the provider reported patch equals Git's changed lines. Evidence is provider-reported, not independently observed → inferred, not observed.
- Add/delete: provider-reported content; verify against Git blob if needed.
- Shell-mediated edit: unknown/file-candidate only.
- Sample is tiny; no coverage generalization.

## Open items

- FileChange ↔ custom_tool_call pairing rule (timestamp/turn ordering only so far; needs a multi-patch-per-turn test).
- F03 (denied/failed), F05–F09, resume/fork, hooks.
- Claude Code half: **blocked** — nested `claude -p` returned `Credit balance is too low` (API 400) because `ANTHROPIC_API_KEY` in the environment takes precedence over the claude.ai login. Not worked around.
- #15 go/no-go requires both providers and a maintainer decision; not recorded here.

## Wrapper variability (found while building the M1.2 adapter)

The JS wrapper around `apply_patch` is not constant: `text(await tools.apply_patch("..."))` and `const result = await tools.apply_patch("..."); text(result)` were both seen, and in one F02 request the model **computed the patch argument with JavaScript** (variants of the clamp signature in arrays) before calling `apply_patch`. A static parse then yields no targets. The adapter records `file.edit.requested` with `targets: null, reason: dynamic_patch_argument`, and effect evidence comes only from the later `FileChange` item.
