#!/usr/bin/env bash
# Build and install this checkout, then launch the bundled Playground.
set -euo pipefail
cd "$(dirname "$0")/.."
exec python3 -B scripts/playground.py start "$@"
