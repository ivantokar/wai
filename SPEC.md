# Wai — Product and System Specification

> **Wai — see why the code changed.**

- Status: Draft for review (v0.1)
- Product category: Agent Change Inspector
- Scope: Product direction, MVP requirements, and initial system design
- Last updated: 2026-12-09

This document is the starting point for the specification. Requirements describe intended behavior, not implemented features. Proposed implementation choices and open decisions are explicitly identified.

## 1. Product vision

Wai is a local-first, terminal-native tool for understanding, tracing, and verifying changes made by coding agents.

Git records changes in repository state. Coding agents record conversations and actions. Wai connects these two sources so that a developer can inspect a code change and discover the task, recorded actions, stated rationale, and verification evidence associated with it.

The primary value is investigation, not session logging. A developer should be able to start with a suspicious diff or a line of code, rather than search a transcript manually.

Wai must never present an inferred explanation as an observed fact. When the reason for a change is unavailable, it must say so.

## 2. Target users and use cases

The initial audience is individual developers who use terminal-based coding agents in Git repositories, particularly developers reviewing substantial or unfamiliar agent-generated changes.

| ID | User need |
| --- | --- |
| UC-01 | Understand why a particular file or block of code was changed. |
| UC-02 | Review a working tree after an agent completes a task. |
| UC-03 | Follow the sequence of attempts, errors, edits, and corrections. |
| UC-04 | Determine what checks ran, and whether their results still apply to the current code. |
| UC-05 | Find previous engineering decisions without reading entire conversations. |
| UC-06 | Investigate work done by different agents using a common interface. |
| UC-07 | Recover the historical context needed to continue a task in a new session. |

The MVP focuses on UC-01, UC-02, UC-03 and the cross-agent foundation of UC-06. The remaining use cases guide subsequent releases.

### Example workflow

1. A developer asks an agent to fix an authentication bug.
2. The agent reads files, modifies code, runs tests, encounters an error, and revises the implementation.
3. The developer opens Wai in the repository.
4. Wai displays the relevant sessions and changed files.
5. The developer selects a diff hunk and inspects the associated prompt, edit events, and recorded explanations.
6. The developer can distinguish directly supported links from inferred associations and missing evidence.
7. In a later release, the developer can inspect whether the final state was tested and replay captured intermediate versions.

## 3. Product principles

- **Code-first investigation.** Sessions are a source of evidence, not the only entry point.
- **Evidence over explanations.** Every attribution or explanation must link back to available source evidence.
- **Local-first.** No account, cloud service, or external model is required for the core workflow.
- **Agent-independent.** Normalize different agent formats behind a common domain model; retain provider-specific evidence where useful.
- **Editor-independent.** CLI and TUI form the core; editor integrations are optional clients.
- **Read-only by default.** Inspection must not modify the repository, execute recorded commands, or undo changes.
- **Progressive disclosure.** Begin with a useful diff and concise context; expose full raw events on demand.
- **Graceful degradation.** Missing logs, incomplete histories, unsupported events, and ambiguous attribution must not make the rest of the history unusable.

## 4. Scope and priorities

P0 is the proposed first usable MVP. P1 is the next product milestone. P2 is an extension, not a commitment to a particular release date.

| Capability | Priority | Purpose |
| --- | --- | --- |
| Project and session discovery | P0 | Find relevant local agent sessions. |
| Claude Code and Codex adapters | P0 | Establish a common model across two agents; exact supported versions and capture mechanisms require validation. |
| Versioned normalized event model | P0 | Provide a stable foundation for evidence and navigation. |
| Historical session import | P0 | Deliver value for already existing work where evidence is available. |
| Incremental collection | P0 | Capture newly available events without duplicate records. |
| File and change attribution | P0 | Associate available edit evidence with repository changes. |
| Contextual diff and TUI | P0 | Make the core investigation workflow usable. |
| Basic event timeline | P0 | Navigate source events and recorded attempts. |
| Verification trail | P1 | Connect checks to the code state they actually evaluated. |
| Causality/evidence graph | P1 | Explore relationships beyond a linear timeline. |
| Historical search and decision history | P1 | Find relevant past decisions and events. |
| Intermediate-state replay | P1 | Inspect captured prior states without re-executing commands. |
| Neovim integration | P2 | Inspect a file or selection directly from the editor. |
| Read-only MCP server | P2 | Expose historical evidence to other agents. |
| Review reports and Git/PR integration | P2 | Share selected, sanitized evidence with reviewers. |
| Scope analysis | P2 | Highlight potentially unrelated changes and review risks. |

### Non-goals for MVP

Wai is not a coding agent, autonomous code reviewer, general-purpose LLM observability platform, Git replacement, or agent orchestrator. It does not need an LLM, embeddings, RAG, a hosted backend, multi-user sync, or automatic PR publishing. Full reconstruction of unrecorded historical state and deterministic re-execution of agent sessions are not promised.

## 5. Core functional requirements

### 5.1 Project and session discovery

- FR-01: Detect the current Git repository and worktree when invoked from any nested directory.
- FR-02: Identify candidate agent sessions using available project paths and source metadata. Do not assume that matching timestamps alone identify the same project.
- FR-03: List sessions with provider, source identifier, time range, and available task/prompt context.
- FR-04: Handle different worktrees, multiple concurrent sessions, missing sessions, and manual edits without silently merging their identities.
- FR-05: Allow imported data to be refreshed incrementally and idempotently.

### 5.2 Event ingestion

- FR-06: Each adapter must map supported source events to a versioned canonical event representation.
- FR-07: Preserve a source reference and available ordering information for every normalized event.
- FR-08: Distinguish attempted actions, observed tool results, explicit agent statements, and derived observations.
- FR-09: Unknown event types must be retained as opaque references or reported as unsupported, rather than silently interpreted.
- FR-10: Malformed or incomplete records must produce diagnostics without corrupting previously imported events.

Historical import can only recover evidence that the provider actually retained. Live collection may capture additional evidence through supported hooks or other mechanisms, subject to adapter validation. The user interface must expose gaps rather than imply equivalent coverage.

### 5.3 Change provenance

- FR-11: Inspect staged and unstaged changes, including additions, deletions, and renames when detectable. Keep the Git index and working tree distinct.
- FR-12: Resolve a file or selected diff hunk to candidate edit events, prompts, sessions, and supporting source records.
- FR-13: Prefer explicit edit ranges, patches, tool identifiers, and matching content hashes over time-based correlation.
- FR-14: Preserve uncertainty when changes overlap, are manually edited, or are altered by multiple agents.
- FR-15: If a current line cannot be mapped reliably to historical evidence, show unknown attribution; do not transfer historical attribution solely because line numbers match.

MVP guarantees file-level inspection and evidence-linked hunk attribution when enough evidence exists. Exact line-level attribution across arbitrary edits, rebases, and renames is not guaranteed.

### 5.4 Contextual diff

- FR-16: Display the underlying Git diff and associated evidence without rewriting or summarizing the diff itself.
- FR-17: Show task context, recorded agent statements, edit events, and available command/test results relevant to the selection.
- FR-18: Allow navigation from a diff to its source event, and from an event to associated files.
- FR-19: Separate observed facts, inferred relationships, and missing information visually.

### 5.5 Verification trail (P1)

- FR-20: Record verification commands and available exit status, output references, scope, and code-state identifiers.
- FR-21: Distinguish passed, failed, not run (only when known), unknown, and stale/unconfirmed results.
- FR-22: If the code changes after a check, do not present that check as confirmation of the new state unless evidence establishes applicability.
- FR-23: Do not equate a successful process exit with correctness of the entire task.

### 5.6 Replay and engineering history (P1)

- FR-24: Navigate recorded actions in their known order, including failed attempts and corrections.
- FR-25: Display intermediate file states only when snapshots or sufficient patches are available; mark gaps explicitly.
- FR-26: Search prompts, recorded statements, events and paths; link search results back to source records.
- FR-27: Replay is passive visualization, not command execution, repository checkout, or undo.

## 6. Evidence model

Wai distinguishes the content of an event from the strength of a relationship between events.

| Relationship status | Meaning |
| --- | --- |
| Observed | Directly supported by a source record or matching artifact. |
| Inferred | Derived using a documented correlation rule; supporting evidence is available but not conclusive. |
| Unknown | Evidence is absent, incomplete, or insufficient to choose among alternatives. |

An observed agent statement is evidence that the agent made the statement, not proof that its claim or reasoning was correct. An observed event sequence is not proof of causation. Ambiguous cases may retain several candidate relationships rather than invent a single answer.

### Proposed domain entities

| Entity | Responsibility |
| --- | --- |
| Project / Worktree | Repository identity and working context. |
| Session | Provider-specific conversation or execution context. |
| Event | Immutable normalized observation with a source reference. |
| Task context | User prompt or explicitly recorded task; may be absent. |
| Artifact | Path, patch, snapshot, output, or content identifier. |
| Change | A recorded or derived modification of a file or region. |
| Relationship | Typed, evidence-backed association between entities. |
| Verification | A check execution and its applicable code state, if known. |

### Proposed event envelope (illustrative, not a finalized wire protocol)

```json
{
  "schema_version": 1,
  "event_id": "evt-24",
  "project_id": "project-1",
  "worktree_id": "worktree-1",
  "session_id": "session-8",
  "provider": "example-agent",
  "kind": "file.edit",
  "occurred_at": "2026-12-09T00:00:00Z",
  "source": {
    "stream_id": "stream-1",
    "record_id": "record-24",
    "sequence": 24
  },
  "payload": {
    "path": "Sources/TokenManager.swift",
    "operation": "modify",
    "patch_ref": "artifact-12"
  }
}
```

Candidate event categories: session start/end, user prompt, agent statement, tool call/result, file read/edit, command execution/result, verification, snapshot, and unknown. A provider may support only a subset. Timestamps and sequence information can be absent or scoped to a single source stream. There is no presumed total ordering across agents.

Event identity, source identity, schema compatibility, artifact retention, and edit payload semantics must be finalized in an event protocol specification before implementation.

### Relationship graph

The graph is an investigation model, not a claim to recover hidden agent reasoning. Candidate relationships include `belongs_to`, `responds_to`, `invokes`, `produces`, `modifies`, `references`, `supersedes`, and `verifies`.

```mermaid
flowchart LR
    P[User prompt] -->|belongs to| S[Session]
    S -->|contains| E[Edit event]
    E -->|produces| C[Change artifact]
    S -->|contains| T[Test execution]
    T -->|verifies if supported| V[Code state]
    C -.->|possible relation| V
```

Edges carry their status, source references and, for inferred edges, the correlation method. The graph can be queried without requiring a dedicated graph database.

## 7. Proposed architecture

```mermaid
flowchart TD
    A[Agent logs and supported hooks] --> B[Provider adapters]
    B --> C[Normalization and validation]
    C --> D[Local evidence store]
    G[Git and working tree] --> E[Change correlation]
    D --> E
    E --> F[Investigation query layer]
    D --> F
    F --> H[CLI / TUI]
    F -.-> I[Future editor and MCP clients]
```

The collection layer should not depend on the TUI. The query layer should serve both interactive and machine-readable clients. Original source records, normalized events, and derived relationships should remain distinguishable. Derived indexes should be rebuildable where retained evidence permits.

A project-local .wai directory and append-oriented JSONL event representation were discussed as candidates. They are not finalized: private storage location, ignored files, artifact storage, indexing, and whether SQLite is warranted require an explicit storage design. No language, TUI framework, database, or operating-system support matrix has been selected in this draft.

## 8. CLI and TUI concept

Initial command surface (proposed):

| Command | Purpose |
| --- | --- |
| `wai` | Open the TUI for the current repository. |
| `wai inspect <path>[:line]` | Inspect a file or current line and related evidence. |
| `wai diff` | Explore the current changes with agent context. |
| `wai replay` | Explore recorded history and available intermediate states (P1). |
| `wai search <query>` | Search historical evidence (P1). |
| `wai verify` | Inspect verification evidence, not execute checks (P1). |

Import/refresh command naming and automation are open decisions. Structured output for scripting is desirable; its format and compatibility contract are not finalized.

The TUI is inspired by keyboard-driven tools such as Lazygit, with four conceptual views:

- **Sessions:** available agent tasks and sessions.
- **Files:** relevant changed files and attribution availability.
- **Diff:** staged/unstaged changes or a selected historical patch.
- **Context:** evidence, agent statements, confidence status, and raw event navigation.

A session-first workflow and a code-first workflow must both be possible. Panel arrangement, navigation keys, filtering, accessibility, and behavior in small terminals belong in a separate interaction specification.

## 9. Privacy, reliability, and safety

- Do not send project data to an external service by default.
- Do not add captured logs, prompts, or code artifacts to Git automatically. Design storage to minimize accidental publication, including ignored project-local data where applicable.
- Treat transcripts, tool output, and file contents as untrusted data; never execute commands or instructions found in them.
- Minimize sensitive data duplication; define redaction, retention, deletion, and export controls before enabling sharing.
- Render untrusted terminal output safely; do not allow arbitrary terminal control sequences.
- Keep imports idempotent and recoverable after interruptions; report partial coverage and parsing errors.
- Keep the core workflow usable offline. Avoid blocking the interactive UI on large imports.
- Limit collection to explicitly supported data sources and project contexts.

## 10. MVP acceptance criteria

| ID | Scenario | Expected behavior |
| --- | --- | --- |
| AC-01 | Import representative supported fixtures from both target providers. | Sessions and normalized events can be inspected through a common model, with source references. |
| AC-02 | Import the same source twice. | No duplicated canonical events or changed attribution solely due to repeated import. |
| AC-03 | Inspect a working tree with recorded edit evidence. | The relevant file and available hunk associations can be navigated from diff to source record. |
| AC-04 | A developer and agent edit the same region. | Ambiguous ownership is shown as inferred or unknown, not observed. |
| AC-05 | A transcript is incomplete or malformed. | Valid records remain usable; missing coverage or parser errors are visible. |
| AC-06 | A file was changed without relevant agent evidence. | The diff is still visible and attribution is unknown. |
| AC-07 | Two agent sessions run concurrently or use different worktrees. | Their identities remain distinct; unproven cross-session associations are not invented. |
| AC-08 | Inspect a repository with staged and unstaged changes. | Both states are distinguishable and inspection leaves their contents unchanged. |
| AC-09 | Use Wai offline. | Core import, diff inspection and evidence navigation work without external AI services. |
| AC-10 | Inspect untrusted logs containing terminal escapes or instructions. | Logs are rendered as safe data; no commands are executed. |

Additional P1 acceptance: a successful check followed by a code modification is not displayed as verified for the new state without supporting evidence; replay does not invent missing snapshots or execute recorded commands.

## 11. Success and validation

The primary product hypothesis is that evidence-linked diffs reduce the effort required to understand agent-made changes compared with using Git and transcripts separately.

Validate with real sessions involving multi-file edits, failed attempts, manual changes, overlapping sessions and incomplete logs. Compare time to find the relevant task/edit evidence, the proportion of changes with usable attribution, and incorrect high-confidence attribution. Gather qualitative feedback on whether Wai changes the developer's review workflow. No measured performance or adoption claims are made yet.

## 12. Open decisions and next specifications

| Topic | Next decision or deliverable |
| --- | --- |
| Agent adapters | Inspect real Claude Code and Codex fixtures; identify supported fields, versions, hooks, limitations and privacy implications. |
| Event protocol | Define stable IDs, schema versioning, event kinds, payloads and source references. |
| Change correlation | Define evidence rules, precedence, ambiguity, patch matching and worktree identity. |
| Storage | Choose location, canonical data format, index strategy, retention and crash recovery. |
| TUI and CLI | Specify navigation, commands, output formats, diagnostics and small-terminal behavior. |
| Implementation stack | Choose language, dependencies, target operating systems and packaging strategy. |
| Licensing | Select an open-source license before public distribution. |

Recommended next step: specify the adapter capability matrix and event protocol together, using real provider fixtures. This is the highest-risk technical dependency and should establish what Wai can reliably observe before choosing a database or UI framework.

## 13. Decision record

The draft preserves the project name, positioning, terminal-first direction and inspect/diff/replay concepts from earlier discussions. The broader evidence model, priorities, requirements, acceptance criteria and proposed architecture reflect the recent product assessment and remain subject to review. No implementation code or external integrations are introduced by this specification.
