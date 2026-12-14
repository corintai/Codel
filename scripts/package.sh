#!/usr/bin/env bash
# Build the native archive on the target OS. No registry credentials or uploads.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release --locked -p codel-cli -p codel-ffi
native=$(cd "${CARGO_TARGET_DIR:-target}/release" && pwd)
version=$("$native/codel" --version | awk '{print $2}')
triple=$(rustc -vV | awk '/^host:/ {print $2}')
case "$(uname)" in
  Darwin) ext=dylib ;;
  Linux) ext=so ;;
  *) echo "Build on Linux or macOS" >&2; exit 2 ;;
esac
name="codel-$version-$triple"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/$name" dist
cp "$native/codel" "$native/libcodel_ffi.$ext" packages/codel-ffi/include/codel.h LICENSE README.md "$work/$name/"
"$work/$name/codel" init --root "$work/example" >/dev/null
"$work/$name/codel" test --root "$work/example" >/dev/null
if "$work/$name/codel" init --root "$work/example" >/dev/null 2>&1; then exit 1; fi
tar -C "$work" -czf "dist/$name.tar.gz" "$name"
(cd dist && shasum -a 256 "$name.tar.gz" > "$name.tar.gz.sha256" && shasum -a 256 -c "$name.tar.gz.sha256")
