#!/usr/bin/env bash
# Every test that CI runs. ci.yml and macos.yml run this same script, so running
# it on a Mac checks what the macOS workflow would. It leaves out doc tests.
set -euo pipefail
cd "$(dirname "$0")/.."

cargo test --workspace --lib --bins --all-features
cargo test --workspace --test '*' --all-features
