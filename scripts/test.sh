#!/usr/bin/env bash
# Runs the helper's tests in the same container as scripts/build.sh.
set -euo pipefail
exec "$(dirname "$0")/build.sh" test --locked "$@"
