#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release --locked -p codel-ffi --features remote-files
python3 scripts/release/bindings.py
