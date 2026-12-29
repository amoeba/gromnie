#!/bin/bash
# Build gromnie-server and deploy it to its Dokku app. See the README.
set -euo pipefail
cd "$(dirname "$0")"
server=${1:?usage: deploy.sh SSH_HOST}
target=x86_64-unknown-linux-musl
root=../..
cargo zigbuild --release --locked --target $target -p gromnie-server --manifest-path $root/Cargo.toml
mkdir -p build
cp Dockerfile "$root/target/$target/release/gromnie-server" build/
COPYFILE_DISABLE=1 tar -c -C build Dockerfile gromnie-server |
  ssh "$server" dokku git:from-archive gromnie-server --
