# Embedded Codel bindings

The Python wheel and the matching npm platform package each contain the
native runtime. Releases ship a self-contained CLI and no separate FFI archive.
Build Standard with `cargo build --release --locked -p codel-ffi`.
Add `--features all-connectors` for Full, `--features postgres,redis` for a subset,
or choose other [connectors](../runtime/connectors.md#build-selection).
Point `CODEL_LIBRARY` at the resulting `libcodel_ffi.so` on Linux or
`libcodel_ffi.dylib` on macOS to override Python and TypeScript discovery or
run the Java binding. Go uses the linker's library path.

## Decision responses

Codel 0.1.4 adds an opt-in envelope with `execution_id` and `decision`.
Only PUBLIC reasons appear in the decision. Keep optional traces private
because operands can reveal input values. Existing `execute` calls keep
their previous result shape.

| Binding | With a structured trace |
| --- | --- |
| C ABI | `{"op":"execute_response","handle":1,"facts":{},"as_of":42,"trace":true}` |
| Python | `policy.execute_response(facts, 42, trace=True)` |
| TypeScript | `policy.executeResponse(facts, 42, true)` |
| Go | `policy.ExecuteResponse(facts, 42, true)` |
| Java | `policy.executeResponse(facts, 42, true)` |

Pass false to omit the trace. Use the SDK and native library from the
same build. For Rust, see [Decision response](../cli/backtesting.md#decision-response).

## Action delivery identity

A managed C ABI `dispatch` without `request_id` starts a new execution.
Use the returned `execution_id` with `action_status` and `recover_actions`
on the same journal. For host-managed requests, supply the host's stable
`request_id` instead. Each delivery carries its own `delivery_id`.
See [Action delivery](../domains/actions/design.md#request-identity).

## Agent capabilities

| Interface | Discover | Query compiled policy |
|---|---|---|
| CLI | `codel capabilities` | `codel inspect [KIND.ID]` |
| Rust | `codel::capabilities()` | `Policy::inspect`, `Policy::usage_index` |
| C ABI | `{"op":"capabilities"}` | `{"op":"inspect","handle":1,"resource":"pipeline.review"}` |
| Python and TypeScript | `capabilities()` | `policy.inspect(resource)` |
| Java | `Policy.capabilities()` | `policy.inspect(resource)` |
| Go | `Capabilities()` | `policy.Inspect(resource)` |

Use the actual handle. Omit the resource to list identifiers (empty
string in Go). These calls use the compiled snapshot. With managed resources,
`inspect` resolves types, event time and field dependencies against the same
snapshot's Catalog and returns its `catalog_revision`. Inspection is static
and does not query providers. The engine
manifest describes this build. The CLI also lists its own commands.
Use the [CLI](../cli/agent-tools.md) for patch previews, finite suites
and editor protocols. Rust exposes `Policy::verify_domain`, backtest and observation comparison
APIs directly. Host map constructors may silently collapse duplicate
keys. Check uniqueness before passing objects. Raw ABI requests and
provider callback JSON reject duplicates recursively.

## Bundled resources

The request `{"op":"spec"}` needs no handle or provider. Its `ok` object
maps paths relative to `spec/` to the UTF-8 content bundled with the library.

A `compile` or `open` request with `resources` loads the [standard runtime](../runtime/README.md)
before allocating a handle. Pass a trusted path or an in-memory JSON object
and a null callback. The ABI never searches the policy directory for resource files.
For example, `{"op":"open","root":"policy","resources":"config/resources.yaml"}`
loads a managed engine. Omit `resources` to compile or open without managed
resources. For `compile`, `open` and `check_sql_schema`, both explicit
`"resources": null` and the obsolete `bindings` key fail with `E_BINDING`.
An object stays fixed across reloads. Request `catalog` to inspect the active
[logical contract](../runtime/catalog.md#resource-catalog). On such handles `start` completes
through the runtime and returns `result` directly. For cancellable calls,
`reserve_run` allocates a token for the handle. Pass it as `run` to `start`,
optionally with a shorter `timeout_ms`. Always release it with `interrupt_run`
using the same handle and token. Interrupting prevents further dispatch.
I/O already in progress can still finish.

The [header](../../packages/codel-ffi/include/codel.h) defines a synchronous UTF-8 JSON interface.
An invocation returns one object with either `ok` or `error`. Release it with
`codel_free`. A callback must reply synchronously with `codel_reply` using
`{"ok": value}` or `{"error":"E_PROVIDER"}`. Return `E_STATE_CONFLICT` only
when a State batch was definitively rejected. No exceptions may cross the ABI.
If the requested historical snapshot is unavailable, return
`{"error":"E_AS_OF_UNAVAILABLE"}` through the callback or `resume`.
Feature failures stop execution. Report a successful Lookup miss as
`{"ok":{"found":false}}` and a stored null as `{"ok":{"found":true,"value":null}}`.
Both yield null in the policy.

| Operation | Input | Successful value |
|---|---|---|
| validate | source | Number of documents validated locally |
| compile | root, optional entry and input filenames, optional `resources` path or JSON object | handle and revision |
| check_sql_schema | trusted `resources` path or object, optional provider_id | [Live SQL schema report](../runtime/connectors.md#check-sql-schemas) without a policy handle |
| catalog | managed handle | Resource Catalog and its revision |
| open | Same inputs as compile, optional reload configuration | Reloadable engine handle and revision |
| snapshot | handle | Independent fixed policy handle and revision |
| revision | handle | Current policy revision string |
| reload | Engine handle | Published revision string |
| reload_status | Engine handle | Active revision, worker mode and most recent reload result |
| execute | handle, facts, as_of | Decision |
| record | handle, facts, as_of | Record with result, trace and observations |
| record_detailed | handle, facts, as_of, optional raw | Record and details. Set raw to true for a serialized Record |
| check_catalog | handle, catalog | Compatible Catalog revision |
| replay | handle, record, optional catalog | Reproduced decision without live callbacks |
| simulate | handle, record, optional catalog | Candidate decision from frozen inputs with strict observation matching |
| close | handle | null |

A `resume` request consumes its pending token once. Supply exactly one
`response` envelope for the current call or a `responses` array for all
remaining calls in declaration order. Each envelope contains either
`ok` or a nonempty string `error`. A malformed request returns `E_SDK`.

Pass the operation name in `op` and UTC Unix seconds in `as_of`.
Compilation resolves imports and validates against the selected input contract.
Keep records private. Release handles explicitly. A close invalidates future
calls while evaluations already holding a policy reference may finish.

Run `npm ci --prefix packages/codel-sdk-typescript` followed by
`bash tests/bindings/run.sh` with Rust, Python 3, Node.js, JDK 11+, Maven,
Go with cgo and a C compiler. Build Python and npm packages with
`bash scripts/package-bindings.sh`. Neither script publishes artifacts.

## Async calls, batches and replay

`execute_batch` takes an array of requests in `facts` and returns decisions
in order. Each request has fresh variables and its own State transaction.
Execution stops at the first failure. Earlier writes remain committed.
The evaluation error message includes the zero-based index, such as `batch[1]`.
Malformed JSON, duplicate keys and invalid request envelopes fail before
execution. Single-request operations require an object in `facts`.
A missing or non-object value yields an outer `E_SDK`, regardless of
its numeric contents. The batch envelope requires an array.
Handle validation precedes numeric input checks. A valid JSON
number such as `1e400` can fail the input contract. Process this error
at the affected index, giving any earlier execution failure priority.
For `record`, `record_json` and `record_detailed`, return the usual recording
response with `E_INPUT_SCHEMA` inside the replayable Record.
For all input rejections, `record` and `record_json` include the error
trace. `record_detailed` keeps tracing disabled, including with `raw: true`.
On input rejection, `details.summary.rules` contains zero evaluated rules,
zero matches and an empty `hits` array for every input type.
Avoid retrying an entire batch with side effects. Use per-request execution
when clients need individual recovery or idempotency.

`record_json` returns the serialized Record as a string. The `replay`
operation accepts either a Record object or this string. Keep the original
JSON numeric tokens intact. The binding contract tests write a numeric
record in each language and replay every record through all four SDKs.

To enable automatic reload, include the optional `reload` object in `open`.
Omitting the object selects manual mode. Select `watch` or `poll` to start
a worker. Closing the engine stops it. Query status with
`{"op":"reload_status","handle":1}` using the returned handle.

The example below opens the [generated starter policy](README.md) from
the working directory of the host process.

```json
{"op":"open","root":"demo","reload":{"mode":"watch","debounce_ms":500,"poll_interval_ms":5000}}
```

The `open`, `compile` and `snapshot` replies include `managed`, which is true
when the handle uses the native runtime. For `open`, pass `host_provider: true`
to use host callbacks. Native mode validates required resources on each
reload. Callback mode rejects an explicit binding path or document.
Both handle types support execution, recording and replay. Close each handle
independently. A failed `reload` preserves the active snapshot. A concurrent
reload returns `E_RELOAD_BUSY`. A reserved run pins the policy and runtime
until `interrupt_run`. A suspended callback keeps its original program across
reloads. See [snapshot lifetime](../architecture.md#snapshots-and-hot-reload).

For resumable execution call `start` with `handle`, `facts` and `as_of`.
The success payload is either `{"result": decision}` or
`{"pending": token, "call": call}`. Perform I/O outside the ABI, then call
`resume` with the same handle, pending token and a `response` object
containing `ok` or `error`. A provider may report `E_TIMEOUT` or
`E_TRANSPORT`. Tokens are single use, handle-scoped and independent of
threads. Call `cancel` with the handle and token to drop a suspended request.
Closing the policy releases all outstanding tokens. Wait before closing
a handle. Cancelling a wait cannot roll back provider calls already in flight.

A pending GET may include a nonempty `siblings` array. Dispatch `call`
followed by the siblings concurrently, then send `responses` in that
order in a single `resume`. Each entry uses the ordinary `ok` or `error`
envelope. A single `response` instead advances to the next member.
Synchronous ABI callbacks stay on the calling thread and run serially.

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-22 | Clarify the policy path for the reload example. |
| 2026-12-22 | Document strict simulation, Catalog checks and detailed recording. |
| 2026-12-19 | Centralize the Embedded Codel bindings reference. |
