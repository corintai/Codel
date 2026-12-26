#!/usr/bin/env bash
set -euo pipefail
export CODEL_CALLER_PWD="$PWD"
cd "$(dirname "${BASH_SOURCE[0]}")/.."
if ! command -v python3 >/dev/null; then
    echo 'Codel requires Python 3.11 or newer.' >&2
    exit 1
fi
exec python3 -B -m scripts.start "$@"
