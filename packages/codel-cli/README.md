# Codel CLI

Build with `cargo build --locked -p codel-cli`. From the repository root use
the bundled pricing example to exercise the same [SDK](../codel-sdk-rust/README.md)
as an embedded application.

```sh
root=examples/risk/risk-pricing
target/debug/codel validate --root "$root"
target/debug/codel resolve --root "$root"
target/debug/codel compile --root "$root"
target/debug/codel execute --root "$root" --facts request.json
target/debug/codel test --root "$root" --expected expected.json
target/debug/codel explain --root "$root" --as-of 1767225600 --record /tmp/codel-record.json
target/debug/codel replay --root "$root" --record /tmp/codel-record.json
```

`--entry` defaults to `registry.yaml`. Validation checks that source alone.
Resolution follows imports. Compilation and execution also read the input
contract selected by `--input` (default `input-schema.yaml`). Facts and expected
JSON files default to `request.json` and `expected.json` under the root.
Record paths resolve from the working directory. Restrict access to records
and explanation output, which can include sensitive inputs and internal reasons.

The CLI uses `Unbound` for new evaluations. Use the SDK to supply external
resources or test State changes. Replay works from the recorded observations.
Successful commands write JSON to stdout. Errors produce a nonzero exit status.
