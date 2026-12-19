# M0.1 controlled local runs — Codex 0.178.0 (partial)

Environment: macOS 27.4, git 2.52.0, `codex exec -s workspace-write` (non-interactive; deviates from #15's "interactive first" requirement), disposable repo outside this repository, synthetic files, committed baseline. No Wai hooks. Tracked in #14 / #15. Paths below are sanitized to `$FX`.

Source location observed: `~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl`. `session_meta.cli_version` = 0.178.0, `originator` = `codex_exec`.

| ID | Prompt intent | Result |
| --- | --- | --- |
| F01 | single-file `apply_patch` edit | Done |
| F02 | create + delete + update in one request | Done |
| F04 | shell write, command exits 3 | Done |
| F03, F05–F09 | — | **Not run** |

## Observed record shapes (this version)

- `apply_patch` is **not** a top-level tool call. It is invoked inside a `response_item/custom_tool_call` named `exec`, whose `input` is JS-like text: `text(await tools.apply_patch("*** Begin Patch\n..."))`. The matching `custom_tool_call_output` has `output: "{}"` — it carries no patch result.
- The actual effect is a separate record: `event_msg/item_completed` with `item.type == "FileChange"`, `status`, `stdout`, and `changes{<abs path>: {type: add|delete|update, content | unified_diff, move_path}}`. Its `id` (`exec-<uuid>`) is **not** the `call_id` of the `custom_tool_call`; the link between them is ordering within the same `turn_id` only. Pairing rule is unresolved (see Open items).
- F01: FileChange `unified_diff` (`@@ -1,2 +1,2 @@` with 1 line of context) matched the independent `git diff` change (`-def add(a, b):` / `+def add(a: int, b: int) -> int:`). Line coordinates differ in context size from Git's 3-line hunk, so matching must be by changed lines, not by hunk header.
- F02: add → `content` only, delete → `content` (old bytes) only, update → `unified_diff`. Three `apply_patch` calls produced two FileChange items (add+delete grouped, update separate); grouping does not map 1:1 to calls.
- F04: `CommandExecution` item with `exit_code: 3`, `command` as argv array (`/bin/zsh -lc ...`), `aggregated_output`. The file was modified by the shell command and **no FileChange record exists** — shell writes are invisible as edits; file-level candidate only (CP-04).
- Command start/end appear as `CommandExecution` item_completed with structured `exit_code`; the legacy `exec_command_end` / `patch_apply_end` shapes from #14 were **not** observed in this version.
- Session/turn identity: `session_meta.id`, `turn_context.turn_id`, `internal_chat_message_metadata_passthrough.turn_id` on response items. User prompt is a `response_item/message` with role `user`; developer/system context is also messages (must be distinguished).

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
