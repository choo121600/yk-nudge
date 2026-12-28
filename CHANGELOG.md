# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- Approval rules (`[[repo]]` in the settings file) decide by repository which
  commands run freely, need a key touch, or are blocked. `yk-nudge check COMMAND`
  shows the decision without running the command. Nothing enforces the rules yet.
- `yk-nudge approve COMMAND` shows a command and exits 0 only after a security
  key touch approves it, for use in the hooks of coding agents. It needs
  `approval_key` in the settings file.
- When the key gives up waiting for a touch, a short message says so instead of
  the notice just disappearing.
- When a request fails at once because the key is still busy with an interrupted
  one, a short message says how long to wait.
- `yk-nudge mute COMMAND` and `yk-nudge unmute COMMAND` choose which commands
  show the notice, everywhere or with `--in DIR` only in one folder. Rules are
  stored in `~/.config/yk-nudge/config.toml`.
- On macOS, `yk-nudge setup` installs a LaunchAgent that sets `SSH_SK_HELPER`
  for apps started outside a shell, and `yk-nudge doctor` checks it.
- An optional settings app in `app/` for setup, a test notice, muted
  commands, and approval rules. It is built from source for now.

### Fixed

- The notice names programs without their directory, so a long path no longer
  hides the command.
- On Linux, the notification closes when the request ends. It is sent over D-Bus,
  so `notify-send` is no longer needed.
- `git pull` is named as such in the notice instead of as `git fetch`.
- Looking up the requesting command no longer delays the notice.
- Terminating the wrapper also stops the real helper.
- A notice that cannot be shown is reported on stderr.
- `setup` for bash on macOS no longer creates a `~/.bash_profile` that hides an
  existing `~/.bash_login` or `~/.profile`.

## [0.2.1] - 2026-12-04

### Added

- `yk-nudge setup` sets `SSH_SK_HELPER` in the startup file of your shell
  (zsh, bash, or fish) inside a marked block. Running it again changes
  nothing, and `yk-nudge setup --undo` removes the block. It creates the
  `yk-nudge-sk-helper` symlink if it is missing, and refuses to touch a file
  that already sets `SSH_SK_HELPER` elsewhere.
- `yk-nudge doctor` says whether yk-nudge is active and prints the command
  that fixes it when it is not.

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

[Unreleased]: https://github.com/choo121600/yk-nudge/compare/v0.2.1...HEAD
[0.2.1]: https://github.com/choo121600/yk-nudge/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/choo121600/yk-nudge/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/choo121600/yk-nudge/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/choo121600/yk-nudge/releases/tag/v0.1.0
