#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 143' TERM
trap 'exit 130' INT
current=$(node -p 'require("./version.json").version')
version=$current
registry=false
while (( $# )); do
  case "$1" in
    --registry) registry=true; shift ;;
    --version) version=${2:?Expected X.Y.Z}; shift 2 ;;
    *) echo "Usage: $0 [--registry] [--version X.Y.Z]" >&2; exit 2 ;;
  esac
done
PYTHONPATH=scripts/release python3 -c 'import sys, version; version.parse(sys.argv[1])' "$version"
platform=$(node -p 'process.platform + "-" + process.arch')
options=(--global --prefix "$work" --ignore-scripts --no-audit --no-fund --include=optional)
if "$registry"; then
  npm install "${options[@]}" "@corint/codel-cli@$version"
else
  dest=$(cd "${CODEL_DIST:-dist}" && pwd)
  npm install "${options[@]}" --offline \
    "$dest/corint-codel-cli-$platform-$version.tgz" "$dest/corint-codel-cli-$version.tgz"
fi
pkg="$work/lib/node_modules/@corint/codel-cli"
layout=$(PYTHONPATH=scripts/release python3 - "$pkg" "$version" "$current" <<'PYTHON'
from pathlib import Path
import sys
from cli_npm import verify_installed

print("full" if verify_installed(Path(sys.argv[1]), sys.argv[2], sys.argv[3]) else "legacy")
PYTHON
)
cli="$work/bin/codel"
printed=$("$cli" --version)
[[ $printed = "codel-cli $version" || $printed = "codel-cli $version (Standard)" ]]
export HOME="$work/home"
if [[ $layout = full ]]; then
  spec=$("$cli" spec --path)
  skill=$("$cli" skill --path)
  [[ "$spec" = "$HOME/.corint/codel/spec" && "$spec" -ef "$skill/../../spec" ]]
  [[ "$skill" = "$HOME/.corint/codel/skills/codel-toolkit" ]]
  "$cli" skill --link "$work/agent/skills" >/dev/null
  [[ "$(readlink "$work/agent/skills/codel-toolkit")" = "$skill" ]]
  source_dir=.
  if [[ $version != "$current" ]]; then source_dir=$pkg; fi
  python3 scripts/release/check_bundle.py --cli --source "$source_dir" "$pkg" "${skill%/skills/codel-toolkit}"
fi
# The first releases used --root. Both read request.json by default.
if [[ $layout = legacy ]]; then
  "$cli" init --root "$work/policy demo"
else
  "$cli" init --policy "$work/policy demo"
fi
(cd "$work/policy demo" && "$cli" test)
(cd "$work/policy demo" && "$cli" execute)
# Backfilled archives can predate Playground even when they bundle the spec.
if [[ $version = "$current" ]]; then
  "$cli" capabilities | python3 -c 'import json,sys; assert json.load(sys.stdin)["connectors"]["enabled"] == []'
fi
if ! "$registry" && [[ $version = "$current" ]]; then
  "$cli" playground --export-examples "$work/offline examples"
  "$cli" repo validate "$work/offline examples" >/dev/null
fi
if "$cli" invalid-command >/dev/null 2>&1; then
  echo 'The npm CLI failed to forward the exit status' >&2
  exit 1
fi
