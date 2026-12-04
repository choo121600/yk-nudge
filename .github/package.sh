#!/usr/bin/env bash
# Package pkg/yk-nudge into dist/yk-nudge-<tag>-<target>.tar.gz.
# Archives are reproducible: fixed order, owner, and mtime (the commit time).
set -euo pipefail

target=$1
version=$(cargo metadata --no-deps --format-version 1 | jq -r '.packages[0].version')
name="yk-nudge-v$version-$target"
mtime=$(git log -1 --format=%ct)

cp README.md LICENSE CHANGELOG.md pkg/
mkdir -p dist
if tar --version 2>/dev/null | grep -q 'GNU tar'; then
  tar -C pkg --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$mtime" \
    -cf - yk-nudge README.md LICENSE CHANGELOG.md
else
  touch -t "$(date -r "$mtime" +%Y%m%d%H%M.%S)" pkg/*
  tar -C pkg --uid 0 --gid 0 --uname root --gname root --no-xattrs -cf - \
    yk-nudge README.md LICENSE CHANGELOG.md
fi | gzip -n -9 > "dist/$name.tar.gz"
echo "dist/$name.tar.gz"
