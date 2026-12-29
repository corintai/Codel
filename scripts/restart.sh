#!/usr/bin/env bash
# Keep the current Playground running until the new build succeeds.
set -euo pipefail
cd "$(dirname "$0")/.."
exec python3 -B scripts/playground.py restart "$@"
