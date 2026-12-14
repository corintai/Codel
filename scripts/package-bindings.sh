#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p dist
python3 -m pip wheel --no-deps --wheel-dir dist packages/codel-sdk-python
npm pack ./packages/codel-sdk-typescript --pack-destination dist
(cd packages/codel-sdk-java && mvn -q package)
cp packages/codel-sdk-java/target/codel-*.jar dist/
tar -C packages -czf dist/codel-sdk-go.tar.gz codel-sdk-go
(cd dist && shasum -a 256 *.whl *.jar *.tgz codel-sdk-go.tar.gz > bindings.sha256 && shasum -a 256 -c bindings.sha256)
