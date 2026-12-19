# M0.1 controlled local runs — Claude Code 2.1.353 (partial)

macOS 27.4, git 2.52.0. Non-interactive `claude -p` with narrow per-invocation `--allowedTools` (deviation from #15's "interactive first"), disposable repo outside this repository, synthetic files, committed baseline, no Wai hooks. History source: `~/.claude/projects/<cwd-slug>/<sessionId>.jsonl` (slug of `/private/tmp/...` is `-private-tmp-...`; slug is not reversible, use the recorded `cwd`). Tracked in #14/#15.

| ID | Scenario | Result |
| --- | --- | --- |
| F01 | `Edit` single file | Done |
| F02 | `Write` create, `Edit`, `Bash rm` | Done |
| F03 | `Edit` without permission | Done — denial reproduced |
| F04 | Bash command, exit 3, shell write | Done |
| F05 | repeated identical snippet | Done |
| F06–F09 | overlap, concurrent/worktree, resume/fork/subagent, hooks | **Not run** |

## Observations

- **Edit** result record (`toolUseResult`): `filePath, oldString, newString, originalFile (string), structuredPatch, userModified, replaceAll`. F01: `structuredPatch` = one hunk `oldStart 1, oldLines 4, newStart 1, newLines 4`, lines `-def add(a, b):` / `+def add(a: int, b: int) -> int:` plus context. Matches independent `git diff` for the changed lines; context size differs from Git's, so match by changed lines + position, not hunk header.
- **F05** (two identical `x = 1`): structuredPatch `oldStart 1, oldLines 5` with the change on line 4 and context → position-distinguishable, as with Codex.
- **Write (create)**: `toolUseResult.type == "create"`, `structuredPatch: []`, `originalFile: null`, record carries `toolResultWriteKind`. Empty patch must not be read as "no change"; content is in `content`.
- **Edit** (F02, `clamp` rename): two-line hunk, `-def clamp(x...`/`+def clamp(value...` — correct.
- **F02 Bash `rm`**: result `{stdout:"", stderr:"", interrupted:false, noOutputExpected:true}`; the deletion is **invisible as a file edit** — file-level candidate only.
- **F03 denial**: `tool_result.is_error = true`, `toolUseResult` is a **string** (`Error: Claude requested permissions to write to ... but you haven't granted it yet.`), file unchanged. Result shape varies (dict vs string) — parsers must accept both.
- **F04**: nonzero exit surfaces only as `is_error=true` and the string `Error: Exit code 3` — no structured exit-code field (parse as text with explicit uncertainty). The shell write to `src/util.py` happened and has no edit record.
- Some tool_use/tool_result records appear twice (second copy with `toolUseResult` absent) — dedupe by native `tool_use_id`/record `uuid`, don't count twice.
- Record envelope keys seen: `parentUuid, isSidechain, promptId, uuid, timestamp, sourceToolAssistantUUID, permissionDecision, cwd, version, entrypoint`. `promptId` links a tool call to the user prompt.
- Write content before overwrite: not tested.

## Supported claims (N = 5 runs)

Edit results with `structuredPatch` support CP-03 inferred hunk association for F01/F02/F05 (provider-reported, not independently observed). Create/Write, Bash writes, and deletions → file-level candidate or unknown. Denied edits correctly show no effect.

## Credential note

The first attempt failed with `Credit balance is too low` because `ANTHROPIC_API_KEY` in the session environment took precedence over the subscription login. Per the maintainer's confirmation, runs used `env -u ANTHROPIC_API_KEY` for the child process only; no settings were changed.
