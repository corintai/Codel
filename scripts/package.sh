#!/usr/bin/env bash
# Build a standalone CLI. Optionally wrap the same binary for npm.
set -euo pipefail
cd "$(dirname "$0")/.."
package=codel-cli
source scripts/connectors.sh
cli="${CARGO_TARGET_DIR:-target}/release/codel"
version=$("$cli" version --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["version"])')
os=$(uname -s | tr '[:upper:]' '[:lower:]')
case "$(uname -m)" in
  x86_64) arch=x64 ;;
  arm64|aarch64) arch=arm64 ;;
  *) exit 2 ;;
esac
name="codel-cli-$version-$os-$arch"
if [[ "$selection" == all ]]; then name="$name-full"; fi
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 143' TERM
trap 'exit 130' INT
dest=${CODEL_DIST:-dist}
mkdir -p "$work/$name" "$dest"
cp "$cli" version.json LICENSE docs/packages/cli/README.md "$work/$name/"
"$cli" spec --export "$work/$name/spec" >/dev/null
"$cli" skill --export "$work/$name/skills/codel-toolkit" >/dev/null
"$cli" capabilities | python3 -c 'import sys,json
if json.load(sys.stdin)["connectors"] != json.load(open(sys.argv[1])):
    sys.exit("Compiled connector set differs from requested features")' "$manifest"
cp "$manifest" "$work/$name/connectors.json"
COPYFILE_DISABLE=1 tar -C "$work" -czf "$dest/$name.tar.gz" "$name"
(cd "$dest" && shasum -a 256 "$name.tar.gz" > "$name.tar.gz.sha256" && shasum -a 256 -c "$name.tar.gz.sha256")
if [[ "$npm" == true ]]; then
  python3 scripts/release/cli_npm.py --platform "$os-$arch"
fi
