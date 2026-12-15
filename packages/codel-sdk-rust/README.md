# Codel Rust SDK

Use the `codel` package in this directory or install a published version with
`cargo add codel`. The SDK embeds the product metadata in `codel::VERSION_JSON`. The [architecture](../../docs/architecture.md)
describes the host boundary. Load once and share the immutable policy across requests.

```rust
use codel::{Policy, Unbound};
use std::path::Path;

fn price() -> codel::Result<codel::Value> {
    let policy = Policy::load(Path::new("examples/risk/risk-pricing"),
                              "registry.yaml", "input-schema.yaml")?;
    let facts = serde_json::json!({"operation":"credit.quote","grade":"B","term_months":24});
    policy.execute(facts, 1767225600, &Unbound)
}
```

`validate` checks one source. `resolve` reads the Registry closure. `check_sources`
can check editor files in memory and compile a Registry with an input contract.
Check the returned `linked` flag and `policy` separately. `Policy::from_sources`
accepts a closed map of source labels and text. Missing imports fail without a
filesystem fallback. `Policy::revision` identifies the source and contract bytes.

## Providing data

Enable the `runtime` feature to use the [standard bindings](../codel-runtime/README.md).
Load them with `policy.runtime(path)?` and pass the runtime to `execute`.
Use `record_runtime` for a tape that also includes verified source timestamps.

Pass a synchronous `Provider` or a thread-safe closure to `execute` or `record`.
The host resolves `Call.binding` within its own permissions. Use a blocking worker
when integrating with an async service. The caller supplies UTC Unix seconds.
See [the scenario providers](tests/scenarios.rs) for complete examples.

| Call kind | Successful response |
|---|---|
| `feature` | Array of source rows for the declared feature |
| `lookup` | Object with `found` and the selected `value` when found |
| `list` | Collection of entries or an authoritative Boolean match |
| `service` | HTTP `status` and a decoded JSON `body` when available |
| `model` | Object with the declared output fields |
| `graph`, `content` | `complete` and, on complete coverage, `count` or `matched` |
| `state` | `found`, plus `value` and an opaque `revision` for an existing record |
| `commit` | Return `{"committed":true}` only after checking all observed baselines and applying the batch. Return an error on conflict or uncertainty. |

The host owns data access, credentials and persistence. A decision returns
action intents. The host chooses whether to act on them. SDK results include
internal reasons and must be filtered before public display.

For in-memory collections, construct a `StaticList` once. Pass the declaration’s
matching mode and the query key to `matches`. Record the resulting Boolean.
Providers must honor `Call.as_of` and report `E_AS_OF_UNAVAILABLE` when they
cannot reproduce historical visibility.

## State commit failures

A conflict returns `E_STATE_CONFLICT` with no writes. For `E_STATE_COMMIT`,
the diagnostic distinguishes a commit that was never attempted, an explicit
rejection and an unknown outcome. If the message contains `commit outcome unknown`,
reconcile with the store before retrying. A timeout can occur after a successful
write. The engine withholds the decision and does not retry the commit.

## Replay

`Policy::record` captures facts, evaluation time, ordered provider interactions,
the execution trace and the decision or error. Protect the entire record as
sensitive data. `Policy::replay` requires the same revision, uses recorded responses
and never invokes a live provider. An inconsistent replay yields `E_REPLAY`.
Authenticate stored records separately if tamper resistance is required.

Use `Policy::record_with` to set `ExecutionLimits` and disable trace events while
retaining the observations needed for replay. Defaults allow 1,000,000 expression
node evaluations and 1,024 provider calls per request. Replay uses the same budgets.

Use `execute_batch(requests, as_of, provider)` for results in request order.
With a [model-service binding](../codel-runtime/README.md#http-model-service),
independent predictions in the current group may run before the first error
is returned. Policies that use State or Service retain sequential execution.
Each evaluation commits independently. A failed evaluation prefixes its
diagnostic message with the zero-based request index, such as `batch[1]`.
A failure ends the batch and preserves earlier commits. Enable the optional `tokio` feature for
`execute_async(facts, as_of, Arc::new(provider)).await`. It runs the engine
on the current Tokio blocking pool. Bound concurrent calls in the host.
`requirements()` exposes referenced resources by kind and ID. A true flag
indicates a State writer.

## Host-driven execution

Use `execute_with_async_provider(facts, as_of, |call| async move { ... })`
for asynchronous I/O on any executor. With Tokio time enabled, `execute_until`
also accepts an absolute deadline before the provider. A shorter Service
timeout can trigger selective fallback. Request expiry stops further calls.
Expiry during commit reports an unknown outcome. CPU work is cooperative.

For manual scheduling, `start(facts, as_of, limits, record)` returns
`Progress::Pending(call, continuation)` or `Progress::Complete(record)`.
Pass a provider result to `continuation.resume(reply)` exactly once.
Dropping it cancels remaining execution. Never assume cancellation rolls
back a dispatched call. The host must enforce deadlines for direct providers.

For [parallel reads](../../spec/0.1/pipeline.md#25-parallel-reads),
`continuation.siblings()` lists the other GETs that may run alongside
`call`. Use `resume_batch(replies)` with the first reply followed by the
siblings in declaration order. Ordinary `resume` advances one call at a
time. Both async execution helpers poll the group concurrently. The default
synchronous `Provider::parallel` uses one scoped thread per GET, up to eight
per group. Override it for a bounded pool or use `OrderedProvider(callback)`
for serial dispatch. Apply host-wide limits across concurrent requests.

`execute_read_batch` gathers a pending read or group per independent request in
each round. A host may dispatch the vector concurrently and must return
one reply per call in input order. Use bounded batches. Policies containing
State writes or non-GET Service steps are rejected. Results stay in request
order. Within a request, only explicit parallel groups allow overlapping calls.

`compare_record` verifies the baseline and simulates the candidate offline.
`simulate` accepts trusted recorded observations. Missing calls return
`E_INCOMPARABLE`. Neither API accepts a live binding.
