#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
node --test "$root/tests/review_flow_eval_test.js" >/dev/null
echo "ok - the review-flow eval plans runs from the private case file, records metrics and flags regressions against an earlier eval"
