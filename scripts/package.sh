#!/usr/bin/env bash
# Standalone CLI only. The SDK build owns the private FFI library.
set -euo pipefail
cd "$(dirname "$0")/.."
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
dest=${CODEL_DIST:-dist}
mkdir -p "$work/$name" "$dest"
cp "$cli" version.json LICENSE packages/codel-cli/README.md "$work/$name/"
tar -C "$work" -czf "$dest/$name.tar.gz" "$name"
(cd "$dest" && shasum -a 256 "$name.tar.gz" > "$name.tar.gz.sha256" && shasum -a 256 -c "$name.tar.gz.sha256")
