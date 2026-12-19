# Claude Code 2.1.353: subagent (sidechain) transcripts

Observed 2026-12-19 with a disposable repository and one `claude -p` run that asked the main agent to delegate a one-line file edit to a subagent (Agent tool).

- A subagent writes its own transcript, separate from the parent: `<session>/subagents/agent-<id>.jsonl` plus `agent-<id>.meta.json`. Records carry `isSidechain: true` and `agentId`. The parent transcript does not contain the subagent's tool calls.
- The first `user` record of that transcript is the parent agent's delegation text, not a human prompt.
- Subagent tool results have **no `toolUseResult`** (no `structuredPatch`, no file path, no original file). Only the `tool_use` input (`old_string`/`new_string` for Edit) and a plain `tool_result` remain.
- The edit did land in the working tree, so before this finding Wai showed that hunk as `unknown` and listed the request as "attempt (no effect)".

Consequence (implemented, `tests/m3_intent.rs`): rule CP-07. A successful Edit request with no reported effect supports an **inferred** `current_attribution` when its changed lines (common leading/trailing context stripped) equal the hunk's removed/added lines exactly and uniquely. Never `content_match` / observed. Failed or denied requests, different content and repeated identical changes give no attribution. Prompts from sidechain streams are labelled `[delegated by parent agent]`.

Not covered: `Write` intents in subagents, multi-edit tools, Codex subagents.
