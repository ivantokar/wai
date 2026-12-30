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

Advisory status (2026-12-30, `cargo audit`): no vulnerabilities. The audit of v0.0.4 failed on RUSTSEC-2026-0194 and RUSTSEC-2026-0195 (`quick-xml` 0.39.4, reached through `syntect`'s `plist-load` feature). Wai uses only the pre-built syntax and theme sets bundled by `two-face`, so XML property-list parsing is not needed: `syntect` is now built with `parsing` and `regex-fancy` only, which removes `quick-xml`, `plist` and `yaml-rust` from the tree. Upgrading `ratatui` to 0.30 removed the `lru` (unsound, RUSTSEC-2026-0002 and -0253) and `paste` (unmaintained) warnings.

One warning remains and is deliberately **not** suppressed: `bincode` 1.3.3 is unmaintained (RUSTSEC-2025-0141). It is required by `syntect`'s `dump-load`, which reads the embedded syntax sets. It only deserializes data compiled into the Wai binary, never user input, and no fixed upgrade exists; the audit keeps reporting it as a warning.

## Releases

Pushing a tag `v*` runs `.github/workflows/release.yml`. A `gate` job (RustSec audit and the full test suite) must pass before anything is built, so a security advisory blocks a release. Then: release builds for `aarch64-apple-darwin`, `x86_64-apple-darwin` (cross-built, not run in CI) and `x86_64-unknown-linux-gnu`, tarballs with SHA-256 files, and a GitHub **pre-release**. macOS binaries are signed with Developer ID and notarized when these repository secrets exist, and are ad-hoc signed (not notarized) otherwise: `APPLE_DEVELOPER_ID_P12_BASE64` and `APPLE_DEVELOPER_ID_P12_PASSWORD` (a Developer ID Application certificate exported as .p12), `APPLE_NOTARY_KEY_P8_BASE64`, `APPLE_NOTARY_KEY_ID` and `APPLE_NOTARY_ISSUER_ID` (an App Store Connect API key). The secrets are not set yet, so every release so far is ad-hoc signed, and the signing and notarization branch of the workflow has **not been run**. A bare command-line binary cannot be stapled; Gatekeeper checks the notarization ticket online.

A Homebrew formula lives in `ivantokar/homebrew-tap` (`Formula/wai.rb`).

## Local verification (v0.0.2)

The CI-built macOS arm64 archive was downloaded, its SHA-256 checked, and run end to end on a disposable repository (register, import, changes, search, graph, groups, clear, JSON); the data file was 0600. The Homebrew formula was installed and `brew test`ed from a temporary local tap pointed at the archive, then removed. This found two defects, both fixed: the database file was created 0644 (fixed in v0.0.2) and the formula looked for the binary in a subdirectory Homebrew had already stripped. Not run locally: the Linux and macOS x86_64 binaries.

## Distribution decision

Wai is distributed through Homebrew (`brew install ivantokar/tap/wai`). Homebrew installs the binary without the download quarantine flag, so Gatekeeper does not block it and Apple notarization is not needed. The maintainer decided on 2026-12-29 not to enrol in the Apple Developer Program. Release archives are ad-hoc signed, with a published SHA-256. A person who downloads a tarball by hand must clear the quarantine flag (`xattr -d com.apple.quarantine wai`). The Developer ID and notarization branch in `release.yml` stays dormant: it only runs if the five `APPLE_*` secrets are configured, and it has never been exercised.

## Not done

Notarization (by decision), Linux arm64, Windows, a changelog, and evaluation by real developers.
