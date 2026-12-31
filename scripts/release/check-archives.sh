#!/usr/bin/env bash
# Verify the same pair of standalone archives in both release modes.
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 143' TERM
trap 'exit 130' INT
unset CODEL_LIBRARY PYTHONPATH NODE_PATH CODEL_TAPES CODEL_VERIFY_TAPES
export CODEL_HOME="$work/home" CODEL_NO_DAEMON=1
version=$(python3 -c 'import json; print(json.load(open("version.json"))["version"])')
dest=${CODEL_DIST:-dist}
archives=("$dest"/codel-cli-"$version"-*.tar.gz)
[[ ${#archives[@]} == 2 ]] || { echo "Expected a Standard and Full archive pair" >&2; exit 1; }
for archive in "${archives[@]}"; do
  tar -xzf "$archive" -C "$work"
done
standard=("$work"/codel-cli-*[0-9]/codel)
python3 - "${standard[0]}" <<'PYTHON'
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
    if json.loads(Path(cli).with_name("version.json").read_text()) != release:
        raise SystemExit(f"Incorrect packaged version.json for {cli}")
    for path in sorted(Path("packages/codel-cli/schema").glob("*.json")):
        actual = json.loads(subprocess.check_output([cli, "schema", path.stem]))
        if actual != json.loads(path.read_text()):
            raise SystemExit(f"Packaged CLI schema differs from {path}")
PYTHON
for root in "${standard[0]%/codel}" "${standard[0]%/codel}-full"; do
  cmp docs/packages/cli/README.md "$root/README.md"
  python3 scripts/release/check_bundle.py --cli "$root"
  python3 scripts/check_playground.py --cli "$root/codel"
  "$root/codel" init --policy "$root/demo"
  "$root/codel" test --policy "$root/demo"
  for example in risk/risk-pricing fraud/identity-fraud agent-governance/tool-call security/data-export fraud/payment; do
    data="$PWD/examples/test/$example"
    args=(--as-of 1767225600)
    if [[ -f "$data/fixtures.json" ]]; then args+=(--fixture "$data/fixtures.json"); fi
    "$root/codel" test -p "examples/policies/${example%/*}" -f "$data/request.json" \
      --expected "$data/expected.json" "${args[@]}"
  done
done
