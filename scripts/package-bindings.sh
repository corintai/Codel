#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
package=codel-ffi
source scripts/connectors.sh
python3 scripts/release/bindings.py
