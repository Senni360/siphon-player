#!/bin/bash
# The checks a push to main needs, since there is no CI: packaging/check.sh
#
# A service's tests run when that service differs from origin/main, and
# always with --all. SIPHON_JOBS=2 limits cargo's jobs for when linking runs
# out of memory (os error 1455).
set -euo pipefail
cd "$(dirname "$0")/.."

all=${1:-}
jobs=${SIPHON_JOBS:+-j $SIPHON_JOBS}

changed() {
    [ "$all" = --all ] ||
        ! git diff --quiet origin/main -- "$1" 2> /dev/null ||
        [ -n "$(git status --porcelain -- "$1")" ]
}

cargo fmt --all -- --check
# shellcheck disable=SC2086
cargo clippy --all-targets $jobs -- -D warnings
# shellcheck disable=SC2086
cargo test --all-targets $jobs
if changed services/friends; then (cd services/friends && npm test); fi
if changed services/edge; then (cd services/edge && npm run check && npm test); fi
echo "check: all passed"
