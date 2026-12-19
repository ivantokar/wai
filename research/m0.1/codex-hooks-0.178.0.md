# Codex 0.178.0: hook payloads (validated 2026-12-19)

Method: disposable repository, a temporary `CODEX_HOME` containing only a `hooks.json` (and a link to the existing login), one `codex exec` run asking for an `apply_patch` edit, a hook script that only appended its stdin to a file. Run with `--dangerously-bypass-hook-trust` for that disposable invocation only; no global Codex configuration was changed.

Findings:
- Hook events delivered: `SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `Stop`. Common fields: `cwd`, `hook_event_name`, `model`, `permission_mode`, `session_id`, `transcript_path`; tool events add `tool_name`, `tool_input`, `tool_use_id`, `turn_id`; `PostToolUse` adds `tool_response`.
- `apply_patch` appears as `tool_name: apply_patch` with `tool_input.command` = the patch text. `tool_response` is a shell-style string ("Exit code: 0 ... Success. Updated the following files: M a.txt"). There is **no structured file effect**, so hooks cannot replace the transcript `FileChange` item for attribution.
- **Hooks do not run until trusted.** Project-level `.codex/hooks.json` was not loaded even with the bypass flag (project trust); only user-level hooks via `CODEX_HOME` ran with it. Without the flag, newly written hooks require persisted hook trust. Consequence for Wai: `wai hooks install --provider codex` writes the file, but live capture stays inactive until the user approves the hook inside Codex. Wai must not bypass or edit that trust.
- Wai's `capture --provider codex` accepted all 7 payloads, answered `{}`, stored prompt and command evidence with `source_mode: hook`, and did not forge a file effect (`tests/m2_3.rs`, fixture `tests/fixtures/hooks/codex-apply-patch.jsonl`, paths tokenized).

Still not covered: Codex fork/resume with hooks, concurrent sessions, hooks inside subagent sessions.
