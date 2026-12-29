#!/usr/bin/env bash
# Build and install the CLI, then start the development server on port 3200.
set -euo pipefail
cd "$(dirname "$0")/.."
exec python3 -B scripts/playground.py start "$@"
