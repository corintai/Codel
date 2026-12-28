#!/usr/bin/env bash
# Bind the exact same-platform Full download to the Standard executable.
set -euo pipefail
cd "$(dirname "$0")/../.."
unset CODEL_FULL_ARCHIVE_SHA256
./scripts/package.sh --connectors all
sums=("${CODEL_DIST:-dist}"/codel-cli-*-full.tar.gz.sha256)
[[ ${#sums[@]} == 1 ]] || { echo "Use an empty release staging directory" >&2; exit 1; }
read -r CODEL_FULL_ARCHIVE_SHA256 _ < "${sums[0]}"
CODEL_FULL_ARCHIVE_BYTES=$(wc -c < "${sums[0]%.sha256}" | tr -d " ")
export CODEL_FULL_ARCHIVE_SHA256 CODEL_FULL_ARCHIVE_BYTES
if [[ ${GITHUB_ONLY:-false} == true ]]; then
  ./scripts/package.sh
else
  ./scripts/package.sh --npm
fi
