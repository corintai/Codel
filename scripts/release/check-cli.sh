#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 143' TERM
trap 'exit 130' INT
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
export HOME="$work/home"
spec=$("$cli" spec --path)
skill=$("$cli" skill --path)
[[ "$spec" = "$HOME/.corint/codel/spec" && "$spec" -ef "$skill/../../spec" ]]
[[ "$skill" = "$HOME/.corint/codel/skills/codel-toolkit" ]]
"$cli" skill --link "$work/agent/skills" >/dev/null
[[ "$(readlink "$work/agent/skills/codel-toolkit")" = "$skill" ]]
python3 scripts/release/check_bundle.py --cli "$work/lib/node_modules/@corint/codel-cli" "${skill%/skills/codel-toolkit}"
"$cli" init --policy "$work/policy demo"
"$cli" test -p "$work/policy demo" -f request.json
(cd "$work/policy demo" && "$cli" execute)
if "$cli" invalid-command >/dev/null 2>&1; then
  echo 'The npm CLI failed to forward the exit status' >&2
  exit 1
fi
