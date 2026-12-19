# Claude Code 2.1.353 hook payloads (F09, partial)

Captured with a per-invocation `claude -p --settings <test file>` whose hook only appended stdin to a file (no global configuration changed). Hook config structure for both Claude (`settings.json`) and Codex (`hooks.json`): `{"hooks": {"<Event>": [{"matcher": "...", "hooks": [{"type": "command", "command": "..."}]}]}}`.

- `UserPromptSubmit`: `cwd, hook_event_name, permission_mode, prompt, prompt_id, session_id, transcript_path`.
- `PreToolUse`: adds `tool_name, tool_input, tool_use_id, context_window, effort, model`; `Edit` input: `file_path, old_string, new_string, replace_all`.
- `PostToolUse`: adds `tool_response, duration_ms`; for `Edit`, `tool_response` carries `filePath, oldString, newString, originalFile, structuredPatch, userModified, replaceAll, contentNotInModelContext` — the same structure as the transcript's `toolUseResult`. `tool_use_id` equals the transcript's `tool_use` id, so hook and transcript observations of one action can be grouped by native identity.
- Fixture: `tests/fixtures/hooks/claude-edit.jsonl` (model/context/transcript path removed, cwd tokenized).

Not validated: Codex hook payloads (requires Codex hook trust; not run), provider behavior when a hook fails or times out, trust prompts for Claude project-level hooks.
