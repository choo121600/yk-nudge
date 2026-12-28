# Security policy

yk-nudge sits between OpenSSH and its security-key helper, so a bug or a
tampered binary could affect SSH authentication and signing. Reports are
taken seriously.

## Supported versions

Only the latest release receives fixes.

## Reporting a vulnerability

Report privately through
[GitHub private vulnerability reporting](https://github.com/choo121600/yk-nudge/security/advisories/new).
Do not open a public issue. Expect an initial reply within 7 days.

## Design guarantees

- The wrapper never reads, writes, or logs the helper protocol on stdin/stdout.
  It only measures how long the real `ssh-sk-helper` runs.
- It never handles key material, PINs, or signatures.
- While handling a request it executes only the real `ssh-sk-helper`, `ps`, and,
  on macOS, the embedded overlay. On Linux it notifies over the session D-Bus.

## Verifying a release

Every release archive has a build provenance attestation and is listed in
`SHA256SUMS`. Release tags are signed.

```sh
gh attestation verify yk-nudge-v0.2.0-universal-apple-darwin.tar.gz -R choo121600/yk-nudge
sha256sum -c --ignore-missing SHA256SUMS   # macOS: shasum -a 256 -c --ignore-missing SHA256SUMS
git tag -v v0.2.0                         # needs the signer in gpg.ssh.allowedSignersFile
```
