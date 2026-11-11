#!/usr/bin/env bash
# Builds the helper in a container: no Rust toolchain on the host.
# Usage: scripts/build.sh            -> cargo build --release --locked
#        scripts/build.sh <cargo args> (e.g. "test --locked")
# The image tag is the MSRV.
set -euo pipefail
cd "$(dirname "$0")/.."
IMAGE=rust:1.99.1-slim
args=("$@")
[[ ${#args[@]} -eq 0 ]] && args=(build --release --locked)
mkdir -p helper/.cargo-home
exec docker run --rm -v "$PWD/helper":/src -w /src -u "$(id -u):$(id -g)" \
  -e CARGO_HOME=/src/.cargo-home "$IMAGE" \
  cargo "${args[@]}"
