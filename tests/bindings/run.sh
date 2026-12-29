#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
out=$(mktemp -d)
cleanup() {
  if [[ -n "${server:-}" ]]; then
    kill "$server" 2>/dev/null || true
    wait "$server" 2>/dev/null || true
  fi
  rm -rf "$out"
}
trap cleanup EXIT
trap 'exit 143' TERM
trap 'exit 130' INT
if [[ "${CODEL_TEST_BASE:-0}" == 1 ]]; then
  cargo build --locked -p codel-ffi -p codel-cli
else
  cargo build --locked -p codel-ffi -p codel-cli --features all-connectors
fi
export CODEL_TAPES="$out"
export CODEL_RELOAD="$out/reload"
mkdir "$CODEL_RELOAD"
printf 'name: demo\nfields: {}\n' >"$CODEL_RELOAD/input-schema.yaml"
cat >"$CODEL_RELOAD/registry.cdl" <<'YAML'
codel: "0.1"
registry: [{when: "true", pipeline: p}]
pipeline:
  id: p
  name: Example
  decision:
    - default: true
      results: {outcome: PASS}
YAML
# Always exercise the native runtime. A supplied fixture may target a disposable RisingWave instance.
if [[ -z "${CODEL_TEST_RESOURCES:-}" ]]; then
  export CODEL_TEST_RESOURCES="$out/runtime.json" CODEL_TEST_DB="sqlite://$out/features.sqlite"
  python3 - "$out" <<'PYTHON'
import json, sqlite3, sys
from pathlib import Path
root = Path(sys.argv[1])
config = json.loads(Path('tests/bindings/velocity.json').read_text())
config["provider"][0].update(id="velocity_sqlite", driver="sqlite", default_schema="main", url="${CODEL_TEST_DB}")
(root / 'runtime.json').write_text(json.dumps(config))
with sqlite3.connect(root / 'features.sqlite') as db:
    db.execute("CREATE TABLE user_counts(user_id TEXT, transaction_count_5m INT, published_at INT, complete_through INT, source_rev TEXT)")
    db.executemany("INSERT INTO user_counts VALUES (?,?,?,?,?)",
                   [("alice",12,118,115,"v1"), ("alice",1,121,121,"v1"), ("bob",1,118,114,"v1"), ("new",0,118,115,"v1"),
                    ("null",None,118,115,"v1"), ("wrong","invalid",118,115,"v1")])
PYTHON
fi
native=$(cd "${CARGO_TARGET_DIR:-target}/debug" && pwd)
case "$(uname)" in
  Darwin) ext=dylib ;;
  Linux) ext=so ;;
esac
export CODEL_LIBRARY="$native/libcodel_ffi.$ext"
export CODEL_TEST_CLI="$native/codel"
# The acceptance runner schedules these separately for per-suite reporting.
if [[ ${1:-} != --contracts-only ]]; then
  PYTHONPATH=packages/codel-sdk-python python3 -B packages/codel-sdk-python/examples/runtime-home/decision.py
  PYTHONPATH=packages/codel-sdk-python python3 tests/runtime/snapshots.py
  PYTHONPATH=packages/codel-sdk-python python3 tests/runtime/model_http.py
  PYTHONPATH=packages/codel-sdk-python python3 tests/runtime/state.py
  PYTHONPATH=packages/codel-sdk-python python3 -B tests/runtime/files.py
  PYTHONPATH=packages/codel-sdk-python python3 tests/runtime/actions.py
  python3 -B examples/test/run.py test --codel "$native/codel"
fi
TZ=Asia/Shanghai PYTHONPATH=packages/codel-sdk-python python3 -B tests/bindings/window_tape.py
export TZ=America/New_York
export CODEL_SLOW_RESOURCES="$out/slow.json"
PYTHONPATH=packages/codel-sdk-python python3 tests/runtime/slow.py "$CODEL_SLOW_RESOURCES" &
server=$!
for _ in {1..200}; do
  [[ -f "$CODEL_SLOW_RESOURCES" ]] && break
  kill -0 "$server"
  sleep 0.05
done
test -s "$CODEL_SLOW_RESOURCES"
PYTHONPATH=packages/codel-sdk-python python3 tests/bindings/contract.py >"$out/python"
node tests/bindings/contract.js >"$out/node"
java=packages/codel-sdk-java
(cd "$java" && mvn -q compile dependency:build-classpath -Dmdep.outputFile=target/classpath.txt)
cp="$java/target/classes:$(cat "$java/target/classpath.txt")"
javac -cp "$cp" -d "$out" tests/bindings/Contract.java
java -cp "$out:$cp" Contract >"$out/java"
export CGO_LDFLAGS="-L$native -Wl,-rpath,$native"
(cd packages/codel-sdk-go && go build -o "$out/go-test" ../../tests/bindings/contract.go)
"$out/go-test" >"$out/go"
export CODEL_VERIFY_TAPES=1
PYTHONPATH=packages/codel-sdk-python python3 tests/bindings/contract.py >/dev/null
node tests/bindings/contract.js >/dev/null
java -cp "$out:$cp" Contract >/dev/null
"$out/go-test" >/dev/null
for lang in node java go; do cmp "$out/python" "$out/$lang"; done
echo "Python, Node, Java and Go passed calendar simulation, shared contracts and 16 numeric replay checks for $(cat "$out/python")"
