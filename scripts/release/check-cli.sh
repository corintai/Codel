#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
version=$(node -p 'require("./version.json").version')
platform=$(node -p 'process.platform + "-" + process.arch')
options=(--global --prefix "$work" --ignore-scripts --no-audit --no-fund --include=optional)
if [[ ${1:-} = --registry ]]; then
  npm install "${options[@]}" "@corint/codel-cli@$version"
else
  dest=$(cd "${CODEL_DIST:-dist}" && pwd)
  npm install "${options[@]}" --offline \
    "$dest/corint-codel-cli-$platform-$version.tgz" "$dest/corint-codel-cli-$version.tgz"
fi
cli="$work/bin/codel"
[[ $("$cli" --version) = "codel-cli $version" ]]
"$cli" init --root "$work/policy demo"
"$cli" test --root "$work/policy demo"
if "$cli" invalid-command >/dev/null 2>&1; then
  echo 'The npm CLI failed to forward the exit status' >&2
  exit 1
fi
