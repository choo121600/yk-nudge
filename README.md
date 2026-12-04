# yk-nudge

Flashes the screen when a YubiKey (FIDO2 / `ed25519-sk`, `ecdsa-sk` SSH keys) is waiting for a touch, and shows which command asked for it — `git push`, `git commit` (SSH signing), `ssh host`, ….

## How it works

OpenSSH runs every security-key operation through `ssh-sk-helper`, and lets you replace it with `SSH_SK_HELPER`. `yk-nudge-sk-helper` is a transparent wrapper: it starts the real helper for the calling OpenSSH build, and if the helper has not finished after 400 ms (meaning it is waiting for a touch) it shows a notice until the operation ends. It never reads or writes the helper protocol, so signing behaves exactly as without it.

This covers both `ssh`/`git push` and `ssh-keygen -Y sign` (git commit signing), which ignores `SSH_ASKPASS`.

- macOS: a click-through red border on every screen with a card naming the command (`yk-nudge-overlay`, AppKit). The pulse is disabled under Reduce Motion.
- Linux: a critical `notify-send` notification.

## Install

With Homebrew (macOS or Linux):

```sh
brew install choo121600/tap/yk-nudge
```

Add to your shell rc:

```sh
export SSH_SK_HELPER="$(brew --prefix)/bin/yk-nudge-sk-helper"
```

From source (needs Rust, and `swiftc` from the Xcode Command Line Tools on macOS):

```sh
make install                # PREFIX defaults to ~/.local
export SSH_SK_HELPER="$HOME/.local/bin/yk-nudge-sk-helper"
```

Check the setup:

```sh
yk-nudge doctor             # resolved real helper, notifier backend, SSH_SK_HELPER
yk-nudge test 3             # show the notice for 3 seconds
```

To remove, `brew uninstall yk-nudge` or `make uninstall`, and drop the `SSH_SK_HELPER` export.

## Configuration

| Variable | Default | Meaning |
| --- | --- | --- |
| `YK_NUDGE_DELAY_MS` | `400` | How long the helper may run before the notice appears |
| `YK_NUDGE_REAL_HELPER` | auto | Path of the real `ssh-sk-helper` |
| `YK_NUDGE_OVERLAY` | next to `yk-nudge` | Path of the macOS overlay binary |

By default the real helper is the one shipped with the calling `ssh` (Homebrew `ssh` uses Homebrew's helper, `/usr/bin/ssh` uses `/usr/libexec/ssh-sk-helper`); the helper protocol is version-specific, so mixing them fails.

## Notes

- If the client is interrupted (Ctrl-C), the wrapper stops the helper immediately so the key does not keep blinking and the device is free for the next command.
- Apple's `/usr/bin/ssh` needs `SecurityKeyProvider` configured to use FIDO keys at all; Homebrew OpenSSH works out of the box.
- GPG card and PIV touches are not detected.
