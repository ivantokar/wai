# Design language

One vocabulary for the CLI and the terminal view (`src/ui.rs`, `src/tui.rs`).

- **Status symbols:** `[✓]` done, `[✗]` failed, `[!]` warning, `[i]` information. Every status is also written as words; colour is decoration only.
- **Flow:** numbered steps `[1]`, next steps introduced with `→`, confirmations as a `?` prompt with the default shown (`[y/N]`). Destructive or outward-facing choices default to no.
- **Colour:** only on a terminal. Off for `NO_COLOR`, `TERM=dumb` and when output is piped, where output is plain text suitable for scripts.
- **Identity:** text logo `wai_`; accent colour cyan for focus; rounded panels in the TUI; status at the right of the tab bar.
- **TUI layout:** three views (Changes, Commits, Sessions) with one key set everywhere (Tab, `1 2 3`, `/`, `g`, `s`, `r`, `?`, Esc, `q`); below 100 columns the panes stack.

## Swift Prompt library evaluation (2026-12-30)

The maintainer's Swift `Prompt` library was evaluated for the CLI prompts and rejected:

- it targets macOS 13+ only (`platforms: .macOS(.v13)`) and depends on Foundation and Rainbow;
- it exposes no C ABI, so Rust would need a Swift bridge, and Linux builds would need the Swift toolchain and runtime;
- that breaks the macOS x86_64 cross build and the Homebrew archives, which are plain Rust binaries.

Decision: keep Wai a single self-contained Rust binary and reproduce the library's vocabulary natively (no new dependencies; the TUI uses ratatui and crossterm). Revisit only if the library gains a portable core.
