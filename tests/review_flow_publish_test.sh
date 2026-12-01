#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
node --test "$root/tests/review_flow_publish_test.js" >/dev/null
echo "ok - review-flow publishes the overview to the terminal's Collie task, and never from a replay"
