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

CI runs `rustsec/audit-check` against the RustSec database on every push. It was not run locally (`cargo-audit` is not installed here), so no clean result is claimed until the first CI run reports.

## Not done

Prebuilt binaries, signing or notarization, Homebrew formula, a release workflow and a changelog. These need a release decision by the maintainer.
