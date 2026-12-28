#!/usr/bin/env bash
# Run the SDK contracts from installed packages with no source or FFI overrides.
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 143' TERM
trap 'exit 130' INT
unset CODEL_LIBRARY PYTHONPATH NODE_PATH CODEL_TAPES CODEL_VERIFY_TAPES
version=$(python3 -c 'import json; print(json.load(open("version.json"))["version"])')
python3 -m venv "$work/env"
py="$work/env/bin/python"
mkdir "$work/app"
cp tests/bindings/{request.json,expected.json,contract.js,devices.json} "$work/app/"
if [[ ${1:-} = --registry ]]; then
  "$py" -m pip install --only-binary=:all: "corint-codel==$version"
  (cd "$work/app" && npm install --no-audit --no-fund "@corint/codel@$version")
else
  # Exercise direct npm pack separately from the release staging script.
  sdk="$work/source/packages/codel-sdk-typescript"
  mkdir -p "$sdk" "$work/source/docs/packages/typescript" "$work/source/scripts/release"
  cp packages/codel-sdk-typescript/{package.json,index.js,index.d.ts} "$sdk/"
  cp docs/packages/typescript/README.md "$work/source/docs/packages/typescript/"
  cp scripts/release/npm-readme.cjs "$work/source/scripts/release/"
  (cd "$sdk" && npm pack --ignore-scripts=false --offline --silent)
  tar -xOzf "$sdk"/corint-codel-"$version".tgz package/README.md | cmp - docs/packages/typescript/README.md
  test ! -e "$sdk/README.md"
  # Simulate an interrupted prepack. A retry must reclaim its own link.
  ln "$work/source/docs/packages/typescript/README.md" "$sdk/README.md"
  (cd "$sdk" && npm pack --ignore-scripts=false --offline --silent)
  test ! -e "$sdk/README.md"
  echo local > "$sdk/README.md"
  if (cd "$sdk" && npm pack --ignore-scripts=false --offline --silent); then
    echo "Direct pack did not protect the existing README" >&2
    exit 1
  fi
  test "$(cat "$sdk/README.md")" = local
  dest=$(cd "${CODEL_DIST:-dist}" && pwd)
  for archive in "$dest"/codel-cli-"$version"-*.tar.gz; do
    tar -xzf "$archive" -C "$work"
  done
  cli=("$work"/codel-cli-*[0-9]/codel)
  cmp docs/packages/cli/README.md "$(dirname "${cli[0]}")/README.md"
  python3 scripts/release/check_bundle.py --cli "$(dirname "${cli[0]}")"
  python3 scripts/check_playground.py --cli "${cli[0]}"
  python3 - "${cli[0]}" <<'PYTHON'
import json
from pathlib import Path
import subprocess
import sys

caps = json.loads(subprocess.check_output([sys.argv[1], "capabilities"]))["connectors"]
if caps["enabled"] or caps != json.loads(Path(sys.argv[1]).with_name("connectors.json").read_text()):
    raise SystemExit("Release CLI must contain only built-in connectors")
full = Path(sys.argv[1]).parent.with_name(Path(sys.argv[1]).parent.name + "-full")
other = json.loads(subprocess.check_output([full / "codel", "capabilities"]))["connectors"]
if other["disabled"] or other["enabled"] != caps["disabled"] or other != json.loads((full / "connectors.json").read_text()):
    raise SystemExit("Full CLI is missing connectors")
release = json.loads(Path("version.json").read_text())
for cli, edition in [(sys.argv[1], "standard"), (full / "codel", "full")]:
    metadata = json.loads(subprocess.check_output([cli, "version", "--json"]))
    if metadata != dict(release, edition=edition):
        raise SystemExit(f"Incorrect release metadata or edition for {cli}")
for path in sorted(Path("packages/codel-cli/schema").glob("*.json")):
    actual = json.loads(subprocess.check_output([sys.argv[1], "schema", path.stem]))
    if actual != json.loads(path.read_text()):
        raise SystemExit(f"Packaged CLI schema differs from {path}")
PYTHON
  "${cli[0]}" init --policy "$work/demo"
  "${cli[0]}" test --policy "$work/demo"
  for example in risk/risk-pricing fraud/identity-fraud agent-governance/tool-call security/data-export fraud/payment; do
    data="$PWD/examples/test/$example"
    args=(--as-of 1767225600)
    if [[ -f "$data/fixtures.json" ]]; then args+=(--fixture "$data/fixtures.json"); fi
    "${cli[0]}" test -p "examples/policies/${example%/*}" -f "$data/request.json" \
      --expected "$data/expected.json" "${args[@]}"
  done
  "$py" -m pip install --no-index "$dest"/corint_codel-"$version"-*.whl
  (cd "$work/app" && npm install --no-audit --no-fund "$dest/corint-codel-$version.tgz" \
    "$dest/corint-codel-$(node -p 'process.platform + "-" + process.arch')-$version.tgz")
fi
cmp docs/packages/typescript/README.md "$work/app/node_modules/@corint/codel/README.md"
"$py" -I scripts/release/check_bundle.py --python "$work/app/node_modules/@corint/codel" \
  "$("$py" -I -c 'from importlib.resources import files; print(files("corint_codel"))')"
"$py" -I -c 'import corint_codel; assert corint_codel.capabilities()["connectors"]["enabled"] == []'
(cd "$work/app" && node -e 'require("node:assert/strict").deepEqual(require("@corint/codel").capabilities().connectors.enabled, [])')
"$py" -I tests/bindings/contract.py > "$work/python"
CODEL_TEST_INSTALLED=1 node "$work/app/contract.js" > "$work/node"
cmp "$work/python" "$work/node"
echo "Installed Python and Node packages agree on $(cat "$work/python")"
