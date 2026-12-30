# Wai

**See why the code changed.**

Wai is a local-first, terminal-native Agent Change Inspector for understanding, tracing, and verifying changes made by coding agents.

## Project status

Early implementation (pre-release). The specification lives in GitHub Issues, which are the source of truth:

- [Product vision and specification index](https://github.com/ivantokar/wai/issues/1)
- [Roadmap and audit](https://github.com/ivantokar/wai/issues/11)
- [All issues](https://github.com/ivantokar/wai/issues)

Implemented: registration per checkout, incremental import of Codex and Claude Code history and live hook capture, contextual Git diff with evidence-qualified claims, committed-change inspection (history), full-text search, an evidence graph, project groups, and an interactive terminal view with guided first-run setup. Attribution is never claimed as observed: exact matches with a provider-reported patch are reported as *inferred*, and for existing commits only as time-qualified `historical_candidate`s. Wai keeps no file-state snapshots. See `CHANGELOG.md` and the audit in [#28](https://github.com/ivantokar/wai/issues/28).

Install (pre-release): `brew install ivantokar/tap/wai`, or download an archive from the [releases](https://github.com/ivantokar/wai/releases) page (SHA-256 files included), or build from source. Documentation: https://ivantokar.com/oss/wai/

```sh
cargo build --release
cd your-repo
wai                     # first run: guided setup (register, import history, optional live capture), then the interactive view
wai changes             # plain output for scripts: wai changes --json, wai sessions, wai search WORDS
wai init --yes          # non-interactive setup: register and import, never touches agent configuration
```

Research evidence behind the design: `research/`. Frozen minimal contract: `docs/contract/`.

## Search

`wai search "token refresh" --kind prompt --from 2026-12-01` searches retained evidence with SQLite FTS5. In the TUI press Ctrl+F. See `docs/search.md`.

## Evidence graph

`wai graph --file src/lib.rs --hunk 1` shows what the evidence does and does not link to a change, with each relation's own status. See `docs/graph.md`.

## License and support

MIT, see `LICENSE`. Supported platforms and tested versions: `docs/support-matrix.md`. Release-gate status: `docs/release-gate.md`.
