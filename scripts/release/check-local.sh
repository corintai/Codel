#!/usr/bin/env bash
# Package and consume this checkout. Never publish or reuse an existing dist.
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 143' TERM
trap 'exit 130' INT
export CODEL_DIST="$work/dist" CODEL_NO_DAEMON=1
unset CODEL_HOME CODEL_LIBRARY NODE_PATH PYTHONPATH
case "${1:-}" in
  --cli-only) export GITHUB_ONLY=true ;;
  "") export GITHUB_ONLY=false ;;
  *) echo "Usage: $0 [--cli-only]" >&2; exit 2 ;;
esac
python3 scripts/release/version.py
bash scripts/release/package-cli.sh
bash scripts/release/check-archives.sh
python3 -B scripts/release/check_upgrade.py
if [[ "$GITHUB_ONLY" == true ]]; then
  echo "Standard and Full CLI archives and upgrade checks passed"
  exit 0
fi
bash scripts/package-bindings.sh
CODEL_HOME="$work/home" bash scripts/release/check-install.sh
bash scripts/release/check-cli.sh

# A local rehearsal can include uncommitted fixes. The release workflow
# still requires a clean, pinned checkout.
crates=(codel-lang codel-compiler codel-engine codel-connectors codel-inference codel-runtime codel)
args=()
for crate in "${crates[@]}"; do args+=(-p "$crate"); done
cargo package --locked --allow-dirty "${args[@]}"
version=$(python3 -c 'import json; print(json.load(open("version.json"))["version"])')
for crate in "${crates[@]}"; do
  cp "${CARGO_TARGET_DIR:-target}/package/$crate-$version.crate" "$CODEL_DIST"
done
bash scripts/release/check-rust.sh
echo "CLI, SDK installers and Rust consumer passed"
