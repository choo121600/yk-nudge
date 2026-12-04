# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.2.0] - 2026-12-04

### Changed

- The macOS overlay is embedded in the `yk-nudge` binary and extracted to
  `~/Library/Caches/yk-nudge/` on first use. `yk-nudge-overlay` is no longer
  installed separately, so `cargo install` gets the full feature set.
- Linux release binaries are static (musl) and run on any distribution.
- Release archives are named by target triple, e.g.
  `yk-nudge-v0.2.0-x86_64-unknown-linux-musl.tar.gz`, so `cargo binstall`
  finds them.

### Added

- Releases include `SHA256SUMS` and GitHub build provenance attestations.
- Release tags are signed, and the release workflow refuses unsigned tags.
- `CHANGELOG.md` and `SECURITY.md`.

### Removed

- `YK_NUDGE_OVERLAY` no longer defaults to a file next to the binary; it is
  only an override.

## [0.1.1] - 2026-12-04

### Added

- Prebuilt binaries for macOS (universal) and Linux (x86_64, aarch64) on
  GitHub releases, and a Homebrew tap.

## [0.1.0] - 2026-12-04

### Added

- `yk-nudge-sk-helper`, a transparent `SSH_SK_HELPER` wrapper that shows a
  notice naming the requesting command while a FIDO key waits for a touch.
- macOS AppKit overlay and Linux `notify-send` notifier.
- `yk-nudge doctor` and `yk-nudge test`.

[Unreleased]: https://github.com/choo121600/yk-nudge/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/choo121600/yk-nudge/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/choo121600/yk-nudge/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/choo121600/yk-nudge/releases/tag/v0.1.0
