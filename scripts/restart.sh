#!/usr/bin/env bash
# Keep the current development server up until the build succeeds.
set -euo pipefail
cd "$(dirname "$0")/.."
exec python3 -B scripts/playground.py restart "$@"
