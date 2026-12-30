# M3 release gate — status (not a release)

Evidence is automated tests in `tests/` (run `cargo test`; last full run: see CI, 0 failed) unless noted. "Partial" means the criterion is met only in the stated respect. No supported-platform or performance claim is made; see "Open before release".

| AC | Status | Evidence / gap |
| --- | --- | --- |
| 01 both providers, common model, source refs | pass (fixtures) | `m1_2` (Codex 0.178.0, Claude Code 2.1.353; small controlled fixtures only) |
| 02 import twice | pass | `m1_2::repeated_import_does_not_duplicate`, `m1_1` idempotent ingest |
| 03 diff → hunk → source | pass | `m1_3`, CLI `wai changes`, TUI shows source id; no raw-record locator view yet |
| 04 developer + agent same region | pass | `m1_3::manual_overlap_defeats_exact_match…`, repeated-snippet test |
| 05 incomplete/malformed transcript | pass | `m1_2` partial last line, malformed JSON diagnostic; `m3_gate` oversize |
| 06 change without evidence | pass | `m1_3::unrelated_manual_change_stays_unknown` |
| 07 concurrent sessions / worktrees | pass | `m2_1`, `m1_1::linked_worktrees…` |
| 08 staged vs unstaged, read-only | pass | `m1_3::staged_and_unstaged…`, `read_only_inspection…` |
| 09 offline | pass | `m3_gate::ac09…` (no network/model dependency); CLI used offline throughout |
| 10 untrusted logs | pass | `m3_gate::ac17/ac20`, `m1_4`; nothing recorded is ever executed |
| 11 registration cancel/confirm | pass | `m1_1::registration_requires_confirmation…` |
| 12 groups incl. new candidates | pass | bounded folder discovery that registers nothing, explicit `--register --yes` for chosen candidates only, rejected selections change nothing, independent labeled comparisons, group removal keeps history (`m2_2`, `m3_groups`) |
| 13 unknown repo / revoked scope | pass | `m2_3`, `m2_4` (scope check per call, generation on inbox rows) |
| 14 hook+importer overlap, crash | pass | overlap/concurrency (`m2_3`); SIGKILL during a 6,000-record import, retry equals the uninterrupted result (`m3_crash`); crash around inbox ack relies on the same per-record transaction, not separately killed |
| 15 malformed/growing/rotated/oversize/credentials | pass | growing, truncated, rotated to a larger different file (`m3_gate`), malformed, oversize, credentials; redaction is best-effort, not a guarantee |
| 16 clear/remove | pass | `m2_4`; derived search index and storage remnants covered by `p1_privacy` (canary text is not recoverable from the data files after `clear` or `remove`; not forensic erasure) |
| 17 hostile config/filenames/transcripts | pass (lazy fetch excluded) | fsmonitor/external diff, clean/smudge filters (validated non-vacuous: plain git runs them, the adapter does not), hostile global config, hostile filenames; lazy fetch/partial clones not tested and not claimed |
| 18 TUI states | pass | empty/no-evidence/tiny/large (12,000 rows) states, and the real binary under a pty enters and leaves the alternate screen on `q` and Esc (`m3_gate`, `m3_pty`; pty test needs python3 and is skipped without it) |
| 19 scope switching with async results | n/a | no async refresh exists yet; revisit when TUI project switching is added |
| 20 plain/JSON redirected | pass | `m3_gate::ac20`; documented diagnostics via stderr |
| 21 migration/storage failure/queue overflow | pass | newer-schema refusal, capture drop when store unavailable, inbox cap, size-capped database fails loudly, keeps committed data and resumes to completion (`m3_gate`) |

## Known limitations (user-facing)

- Attribution is never *observed*: exact reported-patch matches are *inferred* (CP-03). Shell-mediated edits, deletions via shell, and dynamically built `apply_patch` arguments yield file-level candidates or unknown.
- Provider coverage rests on small controlled runs of two CLI versions; Codex fork/subagent sessions are unvalidated; Claude subagent sidechains are flagged but not tested. Codex hooks need the user's own trust approval and were validated once in a disposable repository.
- Redaction is pattern-based and best-effort.
- Search, the evidence graph and committed-change inspection exist. Commit attribution is time-restricted and reported as a `historical_candidate`, never as proof. No verification trail, replay or editor integration (P1/P2); Wai keeps no file-state snapshots, so exact historical state cannot be reconstructed.

## Maintainer decisions (2026-12-19)

- License: **MIT** (`LICENSE`, `Cargo.toml`).
- Platforms: **macOS and Linux** (`docs/support-matrix.md`).
- Partial acceptance criteria: to be finished (done above).
- Benchmarks: **deferred**. No performance, memory or latency claim is made anywhere.

## Still not done (explicitly deferred or out of reach, none is claimed)

- Benchmarks (deferred by the maintainer).
- Real developer evaluation of the product hypothesis (#1 §11): not performed; the maintainer did not address it separately.
- Codex hooks were validated on 2026-12-19 (`research/m0.1/codex-hooks-0.178.0.md`); live capture needs the user to approve the hook inside Codex first. Still untested: Codex fork/subagent sessions with hooks. Claude subagent sessions were validated (`research/m0.1/claude-subagents-2.1.353.md`) and led to rule CP-07.
- Lazy-fetch / partial-clone Git behavior.
- Packaging and release artifacts, dependency license/security review. This is a pre-release (0.0.1) source tree; no release is published.

## P1 status and decisions (2026-12-19)

Delivered after the MVP gate: historical search (`docs/search.md`, CLI and TUI), evidence graph (`docs/graph.md`, CLI and TUI), rule CP-07 (inferred attribution from a successful Edit request, subagent transcripts), rule CP-08 (shell write targets as file-level candidates), validated Codex hook payloads. 113 tests, CI green on macOS and Linux.

**Maintainer decision: file-state snapshots are not collected.** Consequently these are out of scope and not planned: verification trail (#9, needs the state a check ran against), historical state replay (#10 sections 4-5, needs before/after file states), superseded/reverted lineage in the graph, and any upgrade of current attribution beyond `inferred`. The graph and search keep working on retained events and say so explicitly (`gap:` lines).

Still open and unmeasured: benchmarks, packaging and dependency review, developer evaluation, Codex fork/subagent sessions, group graphs, `paths`/`affected` graph queries.

2026-12-29: Codex `AgentMessage` items are now stored (and searchable); all Codex events carry the native session id.

2026-12-29: packaging review started: dependency licenses reviewed (all permissive), release build checked in CI, advisory check added. See `docs/packaging.md`. Prebuilt binaries and distribution remain undone.

2026-12-29: v0.0.1 pre-release published by CI (macOS arm64 and x86_64, Linux x86_64; ad-hoc signed, not notarized). Homebrew formula proposed in ivantokar/homebrew-tap#5. Documentation site live at https://ivantokar.com/oss/wai/ with the terminal theme.

2026-12-29: benchmarks measured and recorded in `docs/benchmarks.md`. They found and fixed O(history) search overhead (migration 5) and unbounded line buffering. Remaining known limit: `changes` and the graph load all events of a checkout (1.1 GB at 396k events).
