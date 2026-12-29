# Codel Runtime

Use the standard Provider to run a policy directly from an application or the CLI.
The engine evaluates policy expressions, aggregation windows, control flow and
State writes. Runtime resolves the named resources, checks source evidence and
performs I/O. Hosts can opt into [Action delivery and recovery](../domains/actions/design.md)
with a separate local journal. Decision uses the same runtime and adds
authentication, publication and its own recovery mechanisms.

| Task | Reference |
|---|---|
| Configure providers, permissions and credentials | [Resource configuration](resources.md) |
| Share contracts or migrate a snapshot | [Resource Catalog](catalog.md) |
| Configure SQL, Redis, files, HTTP or models | [Connectors](connectors.md) |
| Test a frozen Catalog | [CLI commands](../cli/README.md#runtime-home-and-resource-catalog) |

## Query a RisingWave materialized view

The [policy](../../tests/bindings/runtime/registry.yaml) declines a payment when
the five-minute count exceeds ten. The [SQL fixture](../../tests/bindings/velocity.sql)
groups **already windowed** sample events into two published versions. In a real
installation the upstream job computes the five-minute window and publishes
its completeness watermark. Run these commands from the Codel checkout,
with `VELOCITY_DB` set to a disposable RisingWave PostgreSQL URL.

```sh
psql -X "$VELOCITY_DB" -v ON_ERROR_STOP=1 -f tests/bindings/velocity.sql
cargo build --locked -p codel-cli -p codel-ffi --features risingwave
target/debug/codel execute --policy tests/bindings/runtime --as-of 120 \
  --resources tests/bindings/velocity.json
target/debug/codel explain --policy tests/bindings/runtime --as-of 120 \
  --resources tests/bindings/velocity.json --record /tmp/velocity-record.json
target/debug/codel replay --policy tests/bindings/runtime --record /tmp/velocity-record.json
```

Expected decision is `{"outcome":"DECLINE","set":{"count":12}}`. The publication
at second 121 is invisible at 120. The publication at 118 covers events through
115. Its lag equals the configured five-second limit. At 117 the lookup fails
with `E_AS_OF_UNAVAILABLE`. At 120 user `bob` has a stale watermark and gets
`E_FEATURE_FRESHNESS`. Both failures terminate evaluation.
User `new` has a published empty window and gets `PASS`. User `unknown`
has no historical proof and gets `E_AS_OF_UNAVAILABLE`.
Replay reads the tape alone. Keep these files private since they contain facts,
observations and source metadata.

## Embed the same policy

Rust users enable the `runtime` Cargo feature on the `codel` crate. The default
Rust SDK keeps its existing callback API and has no database driver dependency.
The CLI and shared SDK library in this checkout enable the runtime.

```rust
use codel::{Policy, Result, Value};
use std::path::Path;

fn decide() -> Result<Value> {
    let p = Policy::load(Path::new("tests/bindings/runtime"), "registry.yaml", "input-schema.yaml")?;
    let rt = p.runtime(Path::new("tests/bindings/velocity.json"))?;
    p.execute(serde_json::json!({"user_id":"alice"}), 120, &rt)
}
```

```python
from corint_codel import Policy

with Policy("tests/bindings/runtime", resources="tests/bindings/velocity.json") as policy:
    print(policy.execute({"user_id": "alice"}, 120))
```

| SDK | Load an operator-supplied resource file |
|---|---|
| TypeScript | `Policy.withResources(root, path)` |
| Go | `codel.CompileWithResources(root, path)` |
| Java | `Policy.withResources(rootPath, resourcesPath)` |
| C ABI | Supply the file path as `resources` in the `compile` request |

Reuse each runtime for its deployment scope. In Rust use `Runtime::from_json`
to construct one from configuration bytes, optionally `register` an application
Provider under an unused binding name, then call `policy.check_runtime(&rt)`.
Use `policy.record_runtime` to include verified `feature_freshness` in the tape.
A managed foreign handle uses the configured runtime for synchronous, batch
and asynchronous calls. Choose either that handle or a callback-based handle.
Go contexts, TypeScript abort signals, Python task cancellation and Java
future cancellation stop waiting and prevent subsequent provider calls.
In-flight I/O can still complete. Reconcile an already dispatched State
commit before retrying. Rust hosts can use `Runtime::evaluation` to capture
a request start time and deadline before journal admission.

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-19 | Index configuration and the RisingWave walkthrough. |
