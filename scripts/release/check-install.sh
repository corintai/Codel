#!/usr/bin/env bash
# Run the SDK contracts from installed packages with no source or FFI overrides.
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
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
  dest=$(cd "${CODEL_DIST:-dist}" && pwd)
  tar -xzf "$dest"/codel-cli-"$version"-*.tar.gz -C "$work"
  cli=("$work"/codel-cli-*/codel)
  python3 scripts/release/check_bundle.py --cli "$(dirname "${cli[0]}")"
  "${cli[0]}" init --policy "$work/demo"
  "${cli[0]}" test --policy "$work/demo"
  for example in risk/risk-pricing fraud/identity-fraud agent-governance/tool-call security/data-export fraud/payment; do
    data="$PWD/examples/test/$example"
    args=(--as-of 1767225600)
    if [[ -f "$data/fixtures.json" ]]; then args+=(--fixture "$data/fixtures.json"); fi
    "${cli[0]}" test -p "examples/policies/${example%/*}" -f "$data/request.json" \
      --expected "$data/expected.json" "${args[@]}"
  done
  "${cli[0]}" version --json | python3 -c 'import json,sys; assert json.load(sys.stdin)==json.load(open("version.json"))'
  "$py" -m pip install --no-index "$dest"/corint_codel-"$version"-*.whl
  (cd "$work/app" && npm install --no-audit --no-fund "$dest/corint-codel-$version.tgz" \
    "$dest/corint-codel-$(node -p 'process.platform + "-" + process.arch')-$version.tgz")
fi
python3 scripts/release/check_bundle.py "$work/app/node_modules/@corint/codel" \
  "$("$py" -I -c 'from importlib.resources import files; print(files("corint_codel"))')"
"$py" -I tests/bindings/contract.py > "$work/python"
CODEL_TEST_INSTALLED=1 node "$work/app/contract.js" > "$work/node"
cmp "$work/python" "$work/node"
echo "Installed Python and Node packages agree on $(cat "$work/python")"
