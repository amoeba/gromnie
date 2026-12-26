#!/usr/bin/env bash
# Fail if asheron-rs doesn't come from crates.io.
#
# Between releases, gromnie can depend on asheron-rs from GitHub to get fixes
# early. A release can't, so the release workflow runs this first.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

metadata="$(cargo metadata --locked --format-version 1)"
# A package from a local path has no source.
sources="$(jq -r '.packages[] | select(.name == "asheron-rs") | .source // "a local path"' <<<"$metadata")"

if [[ -z "$sources" ]]; then
  echo "error: asheron-rs isn't a dependency, so this check needs updating" >&2
  exit 1
fi

while read -r source; do
  if [[ "$source" != "registry+https://github.com/rust-lang/crates.io-index" ]]; then
    echo "error: asheron-rs comes from $source" >&2
    echo "Release asheron-rs to crates.io and depend on that version in Cargo.toml first." >&2
    exit 1
  fi
done <<<"$sources"

echo "asheron-rs comes from crates.io"
