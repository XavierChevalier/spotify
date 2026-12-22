#!/usr/bin/env bash
# Measures what the user waits for, then checks it against docs/budgets.tsv.
#   scripts/bench.sh          measure and check
#   scripts/bench.sh check    check the last measures only
# Close everything else first: another program at work makes the figures meaningless.
set -euo pipefail
cd "$(dirname "$0")/.."

if [ "${1:-all}" != check ]; then
    for crate in sillon-audio sillon-storage sillon-web-api sillon-presentation sillon-ui sillon-runtime; do
        cargo bench --locked --package "$crate" --benches
    done
fi
python3 scripts/check_budgets.py "${CARGO_TARGET_DIR:-target}/criterion" docs/budgets.tsv
