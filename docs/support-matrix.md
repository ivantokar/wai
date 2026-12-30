# Support matrix (maintainer decision: macOS and Linux)

| Component | Supported | Tested with |
| --- | --- | --- |
| macOS | yes | local macOS (arm64); CI `macos-latest` |
| Linux | yes | CI `ubuntu-latest` (x86_64) |
| Windows | no | not attempted |
| Git | required runtime prerequisite | 2.52.0 locally; CI runner default (version not pinned) |
| Claude Code | history import; live hooks | 2.1.353 (history fixtures, hook payloads) |
| Codex | history import; live hooks (after the user trusts the hook in Codex) | 0.178.0 (history fixtures, hook payloads); guardian-review sidechains are skipped; a fork replaying its parent's history is covered by a synthetic regression test only (no real fork rollout was available), so fork support is **not validated against real data** |

Support means "these combinations were exercised by the automated tests above". Other versions may work but are not claimed. Provider history formats are internal to those tools and can change; unknown record kinds are skipped and counted, never stored.

Performance, memory, database size and hook latency were measured on macOS arm64 only, see `docs/benchmarks.md`; Linux was not measured.
