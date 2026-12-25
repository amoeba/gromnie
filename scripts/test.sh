#!/usr/bin/env bash
# Every test that CI runs. ci.yml and macos.yml run this same script, so running
# it on a Mac checks what the macOS workflow would.
set -euo pipefail
cd "$(dirname "$0")/.."

cargo test --workspace --lib --all-features
cargo test --workspace --test '*' --all-features
