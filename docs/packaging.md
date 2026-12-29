# Packaging and dependency review

Status 2026-12-29. Wai is pre-release (`0.0.1`); nothing is published to a registry or package manager.

## Install from source

```sh
cargo install --path . --locked      # installs `wai`
# or
cargo build --release --locked       # target/release/wai (about 4 MB on macOS arm64)
```

Requirements: a stable Rust toolchain and Git at run time. SQLite (with FTS5) is bundled; there is no system SQLite dependency. CI builds the release profile with `--locked` on macOS and Linux and runs `wai --version`.

## Dependency licenses (134 crates, from `cargo metadata`)

All are permissive: MIT, Apache-2.0, BSD-2-Clause, Zlib, Unlicense, BSL-1.0 or Unicode-3.0, mostly as `MIT OR Apache-2.0`. One crate, `r-efi` (UEFI only, not used on macOS or Linux), lists `LGPL-2.1-or-later` as a third alternative next to MIT and Apache-2.0, so MIT applies. No GPL-only, unlicensed or source-available crate is present. Wai itself is MIT.

Re-run: `cargo metadata --format-version 1` and inspect each package's `license`.

## Security advisories

CI runs `rustsec/audit-check` against the RustSec database on every push. Its first run (2026-12-29) found RUSTSEC-2026-0459 in the bundled SQLite of `libsqlite3-sys` 0.30.1: a database opened together with a crafted sibling `-wal` file can return uninitialized memory. Fixed by upgrading `rusqlite` 0.32 to 0.41 (bundled SQLite 3.54.1, `libsqlite3-sys` 0.39.1); all tests pass unchanged. Wai opens only its own database, but the fix removes the exposure anyway.

The audit also reports warnings, not failures: `paste` (unmaintained) and `lru` (unsound advisories, from the TUI dependency tree). They are transitive and not patched by Wai; check the CI log for the current list.

## Not done

Prebuilt binaries, signing or notarization, Homebrew formula, a release workflow and a changelog. These need a release decision by the maintainer.
