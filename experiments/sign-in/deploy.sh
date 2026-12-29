#!/bin/bash
# Build the service and deploy it to its Dokku app. See the README.
set -euo pipefail
cd "$(dirname "$0")"
server=${1:?usage: deploy.sh SSH_HOST}
target=x86_64-unknown-linux-musl
cargo zigbuild --release --locked --target $target
mkdir -p build
cp Dockerfile "target/$target/release/gromnie-sign-in" build/
COPYFILE_DISABLE=1 tar -c -C build Dockerfile gromnie-sign-in |
  ssh "$server" dokku git:from-archive ac-sign-in --
