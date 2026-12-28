# yk-nudge

[![CI](https://github.com/choo121600/yk-nudge/actions/workflows/ci.yml/badge.svg)](https://github.com/choo121600/yk-nudge/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/choo121600/yk-nudge)](https://github.com/choo121600/yk-nudge/releases)
[![crates.io](https://img.shields.io/crates/v/yk-nudge)](https://crates.io/crates/yk-nudge)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

Flashes the screen when a YubiKey (FIDO2 / `ed25519-sk`, `ecdsa-sk` SSH keys) is waiting for a touch, and shows which command asked for it — `git push`, `git commit` (SSH signing), `ssh host`, ….

## How it works

OpenSSH runs every security-key operation through `ssh-sk-helper`, and lets you replace it with `SSH_SK_HELPER`. `yk-nudge-sk-helper` is a transparent wrapper: it starts the real helper for the calling OpenSSH build, and if the helper has not finished after 400 ms (meaning it is waiting for a touch) it shows a notice until the operation ends. It never reads or writes the helper protocol, so signing behaves exactly as without it.

This covers both `ssh`/`git push` and `ssh-keygen -Y sign` (git commit signing), which ignores `SSH_ASKPASS`.

- macOS: a click-through red border on every screen with a card naming the command (an AppKit overlay embedded in the binary). The pulse is disabled under Reduce Motion.
- Linux: a critical desktop notification, sent over D-Bus and closed when the request ends.

## Install

With Homebrew (macOS or Linux):

```sh
brew install choo121600/tap/yk-nudge
yk-nudge setup
```

`yk-nudge setup` adds a marked block that sets `SSH_SK_HELPER` to your shell startup file (`~/.zshrc`, `~/.bash_profile` on macOS or `~/.bashrc` elsewhere, or `~/.config/fish/conf.d/yk-nudge.fish`), creating the `yk-nudge-sk-helper` symlink if needed. With bash on macOS, an existing `~/.bash_login` or `~/.profile` is used when there is no `~/.bash_profile`. On macOS it also installs a LaunchAgent that sets `SSH_SK_HELPER` for apps started from the Dock or Spotlight; restart open IDEs and git clients afterwards. Running it again is harmless; `yk-nudge setup --undo` removes both. Pass `--shell zsh|bash|fish` to pick a shell other than `$SHELL`. Open a new terminal afterwards.

With Cargo (on macOS, building needs `swiftc` from the Xcode Command Line Tools):

```sh
cargo binstall yk-nudge     # prebuilt release binary
cargo install yk-nudge      # or build from source
yk-nudge setup
```

From a release archive: download `yk-nudge-v<version>-<target>.tar.gz` from [Releases](https://github.com/choo121600/yk-nudge/releases), [verify it](SECURITY.md#verifying-a-release), put `yk-nudge` on your `PATH`, and run `yk-nudge setup`. Linux binaries are static and run on any distribution. The macOS binary is universal but not notarized, so Gatekeeper blocks a browser download until you run `xattr -d com.apple.quarantine yk-nudge`; Homebrew and Cargo installs are unaffected.

From a checkout:

```sh
make install                # PREFIX defaults to ~/.local
yk-nudge setup
```

Check the setup:

```sh
yk-nudge doctor             # real helper, notifier, SSH_SK_HELPER, and how to fix it
yk-nudge test 3             # show the notice for 3 seconds
```

To remove, run `yk-nudge setup --undo`, then `brew uninstall yk-nudge`, `cargo uninstall yk-nudge` (plus `rm ~/.cargo/bin/yk-nudge-sk-helper`), or `make uninstall`, and on macOS delete `~/Library/Caches/yk-nudge`.

## Approve a command with a touch

`yk-nudge approve COMMAND` shows the command and the current folder, and exits 0 only after you touch your security key. It does not run the command. Any failure, including a timeout or a notice that cannot be shown, exits with another status. Call it from a coding agent's pre-command hook for commands that need a person's decision, such as `gh pr merge`.

Name the key in `~/.config/yk-nudge/config.toml`, above any `[[folder]]`:

```toml
approval_key = "~/.ssh/id_ed25519_sk.pub"
```

```sh
yk-nudge approve "gh pr merge 12" && echo approved
```

The key signs a fresh random challenge, and the signature must prove a touch. Mute rules do not apply. This stops mistakes, not a determined bypass: a program running as you can change the hook or the settings, and a hook sees only the command text, not what a script does.

### Choose which commands need approval

Rules match the repository that a command changes, not the folder it runs in:

```toml
[[repo]]
match = "me/*"
preset = "internal"

[[repo]]
match = "me/production"
preset = "internal"
merge = "touch"        # differs from the preset
```

| Setting | Covers | `internal` | `external` | `strict` |
|---|---|---|---|---|
| `branch` | pushing a work branch | allow | allow | touch |
| `contribute` | opening, commenting, reviewing | allow | touch | touch |
| `merge` | merging, pushing the main branch | allow | touch | touch |
| `force_main` | overwriting or deleting the main branch | touch | block | block |
| `release` | releases, tags, packages, running workflows | touch | touch | touch |
| `admin` | keys, secrets, repository settings | touch | touch | touch |

`owner/name` wins over `owner/*`, and repositories without a rule are `external`. A change needs a touch if its repository cannot be determined or the settings file is broken.

```sh
yk-nudge check "gh pr merge 12 -R me/app"
```

`check` only prints the decision; connecting it to agents is up to their hooks. It understands `git push`, `gh`, and package or image publishing, also inside `sh -c`, `$(...)` and pipelines. It does not see what scripts, other programs, or commands run on another computer over `ssh` do.

## Settings app

An optional window in `app/` (Tauri) checks the setup, sets it up or removes it, shows a test notice, and edits muted commands and approval rules. For the rules it suggests your GitHub account and the organizations you administer (through `gh`), and shows what the rules decide for a command you type. It suggests common commands, and folders from `includeIf "gitdir:…"` in your global git config. It needs the `yk-nudge` command installed; signing and notices work without the app. It is not part of the releases yet. Build it with [Bun](https://bun.sh) and the [Tauri prerequisites](https://tauri.app/start/prerequisites/):

```sh
cd app
bun install
bun run tauri build
```

## Configuration

Every command shows the notice unless you mute it:

```sh
yk-nudge mute git commit    # no notice for git commit
yk-nudge mute               # list muted commands
yk-nudge unmute git commit

yk-nudge mute --in ~/OpenSource git commit     # only in this folder and below
yk-nudge unmute --in ~/OpenSource git commit
```

A rule matches the leading words of the command named in the notice, so `git` mutes all of git and `git commit` only commits. Directories (`/usr/bin/git`) and git's global options (`git -C dir commit`) are ignored. Muting hides only the notice; the key still waits for a touch. Rules are stored in `~/.config/yk-nudge/config.toml` (or under `$XDG_CONFIG_HOME`):

```toml
mute = ["git fetch"]

[[folder]]
path = "~/OpenSource"
mute = ["git commit"]
```

Folder rules add to the general ones; they cannot turn a notice back on. The folder is where `ssh` or `ssh-keygen` runs, which for git is the top of the work tree.

Environment variables:

| Variable | Default | Meaning |
| --- | --- | --- |
| `YK_NUDGE_DELAY_MS` | `400` | How long the helper may run before the notice appears |
| `YK_NUDGE_TOUCH_TIMEOUT_MS` | `28000` | A request that ran at least this long is reported as given up by the key |
| `YK_NUDGE_REAL_HELPER` | auto | Path of the real `ssh-sk-helper` |
| `YK_NUDGE_OVERLAY` | embedded | Path of a macOS overlay binary to use instead of the embedded one |

By default the real helper is the one shipped with the calling `ssh` (Homebrew `ssh` uses Homebrew's helper, `/usr/bin/ssh` uses `/usr/libexec/ssh-sk-helper`); the helper protocol is version-specific, so mixing them fails.

## Notes

- If the client is interrupted (Ctrl-C), the wrapper stops the helper immediately so the key does not keep blinking and the device is free for the next command.
- Apple's `/usr/bin/ssh` needs `SecurityKeyProvider` configured to use FIDO keys at all; Homebrew OpenSSH works out of the box.
- A key gives up without a touch after a while (about 29 seconds on the YubiKey tested). yk-nudge then says that the key stopped waiting; run the command again. It goes by the time alone, so a touch in the last second gets the same message.
- After Ctrl-C during a touch wait, the key stays busy until its own timeout and new requests fail with `device not found`. yk-nudge cannot cancel the old request, but it says how long to wait.
- GPG card and PIV touches are not detected.
- On macOS the embedded overlay is written to `~/Library/Caches/yk-nudge/` on first use and reused while its bytes match.

## Security

See [SECURITY.md](SECURITY.md) for how to report a vulnerability and how to verify release archives (checksums, build provenance, signed tags). Changes are listed in [CHANGELOG.md](CHANGELOG.md).
