#!/usr/bin/env bash
# Build a standalone CLI. Optionally wrap the same binary for npm.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ $# -gt 1 || ( $# -eq 1 && $1 != --npm ) ]]; then
  echo "Usage: $0 [--npm]" >&2
  exit 2
fi
cargo build --release --locked -p codel-cli
cli="${CARGO_TARGET_DIR:-target}/release/codel"
version=$("$cli" --version | awk '{print $2}')
os=$(uname -s | tr '[:upper:]' '[:lower:]')
case "$(uname -m)" in
  x86_64) arch=x64 ;;
  arm64|aarch64) arch=arm64 ;;
  *) exit 2 ;;
esac
name="codel-cli-$version-$os-$arch"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 143' TERM
trap 'exit 130' INT
dest=${CODEL_DIST:-dist}
mkdir -p "$work/$name" "$dest"
cp "$cli" version.json LICENSE packages/codel-cli/README.md "$work/$name/"
"$cli" spec --export "$work/$name/spec" >/dev/null
"$cli" skill --export "$work/$name/skills/codel-toolkit" >/dev/null
COPYFILE_DISABLE=1 tar -C "$work" -czf "$dest/$name.tar.gz" "$name"
(cd "$dest" && shasum -a 256 "$name.tar.gz" > "$name.tar.gz.sha256" && shasum -a 256 -c "$name.tar.gz.sha256")
if [[ ${1:-} = --npm ]]; then
  python3 scripts/release/cli_npm.py --platform "$os-$arch"
fi
