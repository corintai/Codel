# Codel Runtime

Use the standard Provider to run a policy directly from an application or the CLI.
The engine evaluates policy expressions, aggregation windows, control flow and
State writes. Runtime resolves the named resources, checks source evidence and
performs I/O. Decision uses the same implementation and adds tenant identity,
publication, a durable journal and recovery.

## Query a RisingWave materialized view

The [policy](../../tests/bindings/runtime/registry.yaml) declines a payment when
the five-minute count exceeds ten. The [SQL fixture](../../tests/bindings/velocity.sql)
groups **already windowed** sample events into two published versions. In a real
installation the upstream job computes the five-minute window and publishes
its completeness watermark. Run these commands from the Codel checkout,
with `VELOCITY_DB` set to a disposable RisingWave PostgreSQL URL.

```sh
psql -X "$VELOCITY_DB" -v ON_ERROR_STOP=1 -f tests/bindings/velocity.sql
cargo build --locked -p codel-cli -p codel-ffi
target/debug/codel execute --root tests/bindings/runtime --as-of 120 \
  --bindings tests/bindings/velocity.json
target/debug/codel explain --root tests/bindings/runtime --as-of 120 \
  --bindings tests/bindings/velocity.json --record /tmp/velocity-record.json
target/debug/codel replay --root tests/bindings/runtime --record /tmp/velocity-record.json
```

Expected decision is `{"outcome":"DECLINE","set":{"count":12}}`. The publication
at second 121 is invisible at 120. The publication at 118 covers events through
115. Its lag equals the configured five-second limit. At 117 the lookup fails
with `E_AS_OF_UNAVAILABLE`. At 120 user `bob` has a stale watermark and gets
`E_FEATURE_FRESHNESS`. Neither failure uses the policy's zero fallback.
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

with Policy("tests/bindings/runtime", bindings="tests/bindings/velocity.json") as policy:
    print(policy.execute({"user_id": "alice"}, 120))
```

| SDK | Load an operator-supplied bindings file |
|---|---|
| TypeScript | `Policy.withBindings(root, path)` |
| Go | `codel.CompileWithBindings(root, path)` |
| Java | `Policy.withBindings(rootPath, bindingsPath)` |
| C ABI | Supply the file path as `bindings` in the `compile` request |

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

## Trusted bindings

Pass a separate JSON file explicitly. Never allow a policy author or an API
request to select it. Files resolve relative to the binding file. Only the
operator controls environment variable names, endpoints, model interpreters,
database access, immutable graph snapshots and local files. Provision a
separate runtime per tenant. Use restricted database roles, row scopes and
separate Redis keyspaces. When Decision sets the tenant, SQL bindings need
`scope: {"tenant_id":"acme"}` matching that tenant. Set `tenant_column` to
select another fixed column. Redis bindings require `key_prefix: "acme:"`
matching the tenant. Runtime always prepends this prefix to the request key.
The prefix is one identifier followed by a colon. The State prefix `codel:`
is reserved. Only set `shared: true` for an explicitly shared dataset or a
dedicated connection whose access controls already enforce isolation.
This disables the tenant comparison and retains the configured scope or prefix.

| Binding map | What is configured |
|---|---|
| `datasources` | SQL or Redis reads for a named set of resources |
| `freshness` | Per-Feature expected source revision and maximum lag |
| `lists`, `list_files` | Static arrays or JSON files with atomic refresh on a due lookup |
| `models` | Published HTTP model or local XGBoost / LightGBM artifact |
| `graphs` | Directed edge pairs and a set of target IDs for a named relation and predicate |
| `contents` | A named regular-expression detector on the original text |
| `states` | SQLite file or namespaced PostgreSQL or Redis storage |
| `services` | Base URL, authentication and transport limits for declared Service operations |
| `providers` | Custom HTTP backends for resource calls other than Service |

### SQL and Redis

Start from the [bindings fixture](../../tests/bindings/velocity.json).
For SQL set `driver` to `risingwave`, `postgres`, `sqlite`, `mysql` or
`clickhouse`. Set `url_env` to the variable holding the connection URL.
ClickHouse uses its HTTP endpoint. An unqualified table needs `default_schema`
(`main` for SQLite). Optional `scope` maps column names to constant values
added to every query. The SQL pool defaults to four connections. The source
timeout defaults to 3000 ms.

Each entry in `resources` is keyed by Feature name or List ID. For SELECT,
`table`, sorted `keys` and `field` must match the policy. The field defaults
to the resource name. Parameters are bound separately from identifiers.
Row-based Features use one dimension key and a field containing a complete
JSON array of rows. For aggregation and elapsed time, the key must match
the declared dimension. Every row must repeat that dimension with the same
typed value. A missing or mismatched dimension rejects the snapshot. Use an
explicit empty array for a verified empty history. SQL Lists use no keys and
a field containing an array. A positive `cache_ttl` reuses the validated List
for its cutoff and matching mode, bounded by a positive `reload_interval`.
Explicit zero disables caching. See [snapshot tests](../../tests/runtime/snapshots.py).
Set `json: true` to decode a text field containing JSON.

For published snapshots, configure `visible_at` with the timestamp column.
The latest version at or before the cutoff must be unique. An optional
`found` column can prove an absent key. A present SQL NULL remains null.
A protected Feature also needs `watermark` and `source_revision` columns.
Times are integer Unix seconds. Require a matching revision,
`0 ≤ watermark ≤ visible_at ≤ as_of` and `as_of − watermark ≤ max_lag_seconds`.
A verified miss may use the configured fallback. A missing historical row
alone cannot prove a miss. For example, a grouped view may omit users with
zero events. Publish a row with `found=false` and valid evidence for each
known absent user, or a row with a verified count of zero. Unknown history
stops the decision. For a remote Provider the runtime sends
`X-Corint-Require-Freshness: 1` and expects a response like this.

```json
{"data":{"found":true,"value":12},"freshness":{"visible_at":118,"watermark":115,"source_revision":"v1"}}
```

A live-only source must explicitly set `current: true` on the mapping and omit
visibility and watermark columns. The requested cutoff must match the UTC
second at evaluation or batch start. Work crossing a second boundary keeps
that initial cutoff. A current source cannot reproduce a historical snapshot.
For Redis use this mode with GET or HGET, `driver: "redis"` and `key_prefix`. The default
result is a string. Set `json: true` for JSON-encoded numbers and objects.
For unprotected lookups `cache_ttl_seconds` enables bounded reuse of found
values, including null. Historical cache entries include the evaluation cutoff.
No cache is enabled by default. Protected reads always recheck the source.

### Other resources

The following are independent binding examples. A file List uses the policy's
`reload_interval` in seconds. A failed refresh fails the read. Graph counts
distinct target nodes through the specified hop bound, excluding the start
even on cycles. For external graph stores or more complex content analysis
configure an HTTP Provider.

```json
{
  "lists": {"blocked": ["acct-7"]},
  "list_files": {"watch": {"path": "watch.json"}},
  "graphs": {"network": {"relation":"shared", "target":"blocked", "edges":[[1,2],[2,3]], "targets":[3]}},
  "contents": {"scanner": {"detector":"restricted", "pattern":"(?i)restricted"}},
  "states": {
    "local": {"path":"state.sqlite"},
    "shared": {"driver":"postgres","url_env":"STATE_URL","namespace":"payments"}
  },
  "services": {"signals": {"url":"https://signals.example.invalid","token_env":"SIGNALS_TOKEN"}},
  "providers": {"remote": {"url":"https://provider.example.invalid/call","status_url":"https://provider.example.invalid/status"}}
}
```

Use `driver: "redis"` for Redis State. SQLite creates `codel_state` and
`codel_receipt`. PostgreSQL creates `codel_kv`. Redis uses a hash scoped
to namespace, binding and host identity. Migrate any existing State explicitly
before switching storage formats. The runtime checks all observed revisions
before applying a batch. One policy evaluation may write to one State binding.
SQLite lock waiting uses `busy_timeout_ms` (default 5000), capped by the time
left. A refused transaction start is safe to retry with the same idempotency
key. Decision drops a built-in receipt after the journal has finalized the
transaction. Retain receipts for every unresolved request.
HTTP reads support `timeout_ms`, `concurrency`, `read_retries` (0–2) and
`trip_after`. Service, model and commit calls are never automatically retried.
For Service the smaller of the binding timeout and policy timeout applies.
Keep the host journal for cross-process idempotency and reconciliation.

### HTTP model service

Use `models.<provider>` with `driver: "http"` for the independent Decision
`model-service`. The client needs only the published **model** object with
`identity` and `profile`. Keep the artifact, publication credentials and
Python dependencies on the service. The generic `providers` map speaks
the Codel Call protocol and cannot be pointed at `/v1/predict`.

During deployment, save the approved version's
`GET /v1/models/{model_id}/versions/{revision}/test-config` response as
`test-config.json`. The following example extracts just the model metadata.
Change the endpoint and tenant to match the deployment.

```python
import json
from pathlib import Path

model = json.loads(Path("test-config.json").read_text())["model"]
binding = dict(driver="http", endpoint="http://127.0.0.1:8380",
               tenant="local", model=model, timeout_ms=1000, concurrency=8)
Path("bindings.json").write_text(json.dumps({"models": {"predictor": binding}}))
```

For a policy that already uses other resources, merge this entry into its
bindings. This declaration matches the [real-service test](../../tests/runtime/model_service.py).

```yaml
model:
  id: risk
  provider: predictor
  revision: fixture-v1
  params: {age: facts.age, amount: facts.amount, count: facts.count}
  fields: {risk: NUMBER}
```

The policy ID is a local name. The binding pins the published model ID.
Use the exact published revision and all input and output names. The
service accepts numeric, boolean and string inputs. Missing policy facts
still fail before prediction. Declare all outputs as `NUMBER`. The runtime
orders named values by the schema, checks output names and ranges, and
exposes `model.risk.risk` in this example.

- Use the service base URL. Plain HTTP permits only `127.0.0.1` and `[::1]`.
  For HTTPS set `tls` in the binding with PEM file paths `ca_path`,
  `certificate_path` and `private_key_path` for mutual TLS.
- The required `tenant` sets `X-Corint-Tenant` and must match the Decision
  tenant. Activation checks the schema and execution hashes, then calls
  `POST /v1/describe` to verify identity, readiness and runtime build.
- Each `POST /v1/predict` or `POST /v1/predict-batch` checks the execution
  identity, unique invocation ID and SHA-256 of typed, ordered inputs.
  The client follows no redirects, retries no predictions and never
  substitutes a local score. The shortest of the remaining decision budget,
  the model timeout and optional `timeout_ms` applies. Default concurrency
  is 64 HTTP requests per binding.
- SDK `execute_batch` gathers reached predictions by binding for policies
  without State or Service. Groups contain at most 128 requests and share
  a deadline. Request and response bodies each have a 1 MiB limit.
  Results retain input order. A failed row reports its original zero-based
  index. Other rows in the group may already have run. Recording and offline
  replay continue to work for individual decisions.

### Local models

For `models`, configure `driver` (`xgboost` or `lightgbm`), `artifact`,
`sha256`, `revision`, ordered `inputs` and one numeric `output`. The optional
`python` path selects an interpreter with NumPy and the corresponding
inference library. Each model starts one private Python worker at load time.
The worker checks the artifact digest, input width and output shape before
activation. The configured inputs must match all declared parameters. For a multi-output
model use the HTTP binding above. See [the executable model example](../../tests/runtime/models.py).

## Verification

Run `bash tests/bindings/run.sh` for the SQLite contract across four languages.
To repeat it on the disposable RisingWave fixture, set
`CODEL_TEST_BINDINGS=tests/bindings/velocity.json` and `VELOCITY_DB`.
The [State checks](../../tests/runtime/state.py) use temporary SQLite storage
and optional disposable databases from `TEST_POSTGRES` and `TEST_REDIS`.
With the native library built, set `PYTHONPATH=packages/codel-sdk-python`
and `CODEL_LIBRARY` to its absolute path. Run `python3 tests/runtime/databases.py`
with Docker for isolated MySQL 8.4 and ClickHouse 25.8 checks. The tests use
the embedded connectors directly and stop their containers after each run.

The [protocol test](../../tests/runtime/model_http.py) runs with the standard
bindings suite. To exercise real models, use the Decision inference environment
and its fixture generator with a built Codel native library. This starts an
isolated service on a temporary port. To also run Decision HTTP checks,
build `corint-decision-server` in that checkout and set `CODEL_TEST_DECISION=1`.

```sh
D=../corint-decision
PYTHONPATH="packages/codel-sdk-python:$D/crates/corint-decision-inference/python:$D/tests" \
  OMP_NUM_THREADS=1 "$D/.venv-inference/bin/python" tests/runtime/model_service.py
```
