#!/usr/bin/env bash
# Everything a change must pass. CI runs exactly this.
#   scripts/check.sh          all steps
#   scripts/check.sh lint     format and clippy only
#   scripts/check.sh test     tests only, visual regression included
# Needs a JDK: the Android ports are tested against a real JVM.
set -euo pipefail
cd "$(dirname "$0")/.."

lint() {
    cargo fmt --all --check
    cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
}

run_tests() {
    cargo test --workspace --locked
}

case "${1:-all}" in
    lint) lint ;;
    test) run_tests ;;
    all) lint && run_tests ;;
    *)
        echo "usage: $0 [lint|test]" >&2
        exit 2
        ;;
esac
