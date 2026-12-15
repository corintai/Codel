#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
cargo build --locked -p codel-ffi -p codel-cli
export CODEL_TAPES="$out"
native=$(cd "${CARGO_TARGET_DIR:-target}/debug" && pwd)
case "$(uname)" in
  Darwin) ext=dylib ;;
  Linux) ext=so ;;
esac
export CODEL_LIBRARY="$native/libcodel_ffi.$ext"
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
echo "Python, Node, Java and Go passed shared contracts and 16 numeric replay checks for $(cat "$out/python")"
