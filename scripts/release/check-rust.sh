#!/usr/bin/env bash
# Exercise the packaged library outside the workspace, before and after upload.
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 143' TERM
trap 'exit 130' INT
version=$(python3 -c 'import json; print(json.load(open("version.json"))["version"])')
mkdir "$work/src"
cat > "$work/Cargo.toml" <<EOF
[package]
name = "sdk-consumer"
version = "0.0.0"
edition = "2021"

[dependencies]
codel = { version = "=$version", features = ["runtime"] }
EOF
if [[ ${1:-} != --registry ]]; then
  echo '[patch.crates-io]' >> "$work/Cargo.toml"
  for name in codel codel-lang codel-compiler codel-engine codel-connectors codel-inference codel-runtime; do
    # Crates normalize mtimes. Use extraction time so Cargo rebuilds changed
    # sources when we verify an unreleased version again in the shared target.
    tar -xmzf "${CODEL_DIST:-dist}/$name-$version.crate" -C "$work"
    cmp docs/packages/README.md "$work/$name-$version/README.md"
    if [[ $name = codel ]]; then
      python3 scripts/release/check_bundle.py "$work/$name-$version"
    fi
    echo "$name = { path = \"$name-$version\" }" >> "$work/Cargo.toml"
  done
fi
cat > "$work/src/main.rs" <<'RS'
use codel::{Policy, Unbound, Value};
fn main() {
    let _ = codel::Runtime::default();
    let policy = Policy::load(std::path::Path::new("examples/policies/risk"),
                              "registry.yaml", "input-schema.yaml").unwrap();
    let facts: Value = r#"{"operation":"credit.rate","grade":"B","term_months":24}"#.parse().unwrap();
    assert_eq!(policy.execute(facts, 1767225600, &Unbound).unwrap()["outcome"], "APPROVE");
    assert_eq!(codel::VERSION_JSON, std::fs::read_to_string("version.json").unwrap());
    assert_eq!(codel::spec::get("versions.json").unwrap(),
               std::fs::read_to_string("spec/versions.json").unwrap());
    for (path, text) in codel::spec::FILES {
        assert!(*text == std::fs::read_to_string(format!("spec/{path}")).unwrap(), "spec/{path}");
    }
}
RS
cargo run --manifest-path "$work/Cargo.toml" --target-dir "${CARGO_TARGET_DIR:-$PWD/target}/sdk-consumer"
