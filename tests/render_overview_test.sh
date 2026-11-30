#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
node --test "$root/tests/render_overview_test.js" >/dev/null
echo "ok - the PR overview is assembled from the explainer's items and a review block whose verdict tracks the final finding set"
