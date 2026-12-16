# Codel Rust SDK

Use the `codel` package in this directory or install a published version with
`cargo add codel`. The SDK embeds the product metadata in `codel::VERSION_JSON`. The [architecture](../../docs/architecture.md)
describes the host boundary. Load once and share the immutable policy across requests.

Read the offline language manifest with `codel::spec::get("versions.json")`.
Iterate `codel::spec::FILES` for all paths and UTF-8 documents in the crate's
`spec/` directory.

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
Load an entire trusted directory with `let repo = codel::Repository::load(root)?;`.
This resolves the unique Registry, input schema, imports and optional
`bindings.yaml`. Call `repo.policy.execute(facts, now, &repo.runtime)?`.
Use [`Repository::load_with`](../codel-runtime/README.md#trusted-bindings)
for application authorization before opening resources. Packaged deployments
can call `Repository::from_sources_with` on the captured files.
For compilation alone use `Policy::load_repository(root)`. For a separate
binding file use `policy.runtime(path)?`.
Use `record_runtime` for a tape that also includes verified source timestamps.

Pass a synchronous `Provider` or a thread-safe closure to `execute` or `record`.
The host resolves `Call.binding` within its own permissions. Use a blocking worker
when integrating with an async service. The caller supplies UTC Unix seconds.
See [the scenario providers](tests/scenarios.rs) for complete examples.

| Call kind | Successful response |
|---|---|
| `feature` | Array of source rows or a tagged aggregate, e.g. `{"aggregate":"COUNT","value":6}` |
| `lookup` | Object with `found` and the selected `value` when found |
| `list` | Collection of entries or an authoritative Boolean match |
| `service` | HTTP `status` and a decoded JSON `body` when available. The engine checks [typed fields](../../spec/0.1/service.md#typed-response-fields) after mapping. |
| `model` | Object with the declared output fields |
| `graph` | `complete` and, on complete coverage, `count` |
| `state` | `found`, plus `value` and an opaque `revision` for an existing record |
| `commit` | Return `{"committed":true}` only after checking all observed baselines and applying the batch. Return an error on conflict or uncertainty. |

The host owns data access, credentials and persistence. A decision returns
action intents. The host chooses whether to act on them. SDK results include
internal reasons and must be filtered before public display.

For in-memory collections, construct a `StaticList` once. Pass the declaration’s
matching mode and the query key to `matches`. Record the resulting Boolean.
Inspect the planned filters, dimension, projection and window with
`policy.feature_query(id)`. Use `policy.runtime(path)` or call
`policy.check_runtime(&runtime)` before executing a policy with SQL events.
This compiles the physical templates for that policy and provider.

A provider returning a tagged aggregate must apply every filter and use the
declared dimension, time bounds and method. COUNT and DISTINCT return
nonnegative exact integers. SUM, AVG, MIN and MAX return a number or null
when no non-null value matches. See [event aggregation](../codel-runtime/README.md#event-aggregation).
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

## Snapshots and hot reload

```rust
use codel::Engine;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let engine = Engine::open("examples/risk/risk-pricing")?;
    let pinned = engine.snapshot();
    let published = engine.reload()?;
    println!("{} -> {}", pinned.revision(), published.revision());
    let facts = serde_json::json!({"operation":"credit.quote","grade":"B","term_months":24});
    println!("{}", pinned.execute(facts.clone(), 1767225600)?);
    println!("{}", engine.execute(facts, 1767225600)?);
    Ok(())
}
```

Keep one engine per independent deployment. Enable the `runtime` feature for
repository bindings. Use `Engine::open_files` to select an explicit entry,
contract or bindings path. To supply a host provider, open with
`Engine::open_for_provider(root, entry, input)` and execute through
`pinned.policy.execute(facts, as_of, &provider)`.

For custom deployments, `Engine::with_loader` passes a scoped
`CompilationCache` to the host. Use `cache.load_with` for a directory or
`cache.from_sources_with` for a closed package. Both rerun the binding validator
on every load. `reload_if` checks a host precondition before loading.
`ReloadError::Busy`, `Stale` and `Invalid` preserve the previous snapshot.
See [snapshot lifetime](../../docs/architecture.md#snapshots-and-hot-reload).

## Automatic reload

The default is `manual`. Use `watch` for filesystem notifications or `poll`
for periodic checks. A failed update leaves the current policy active.
See [automatic reload](../../docs/architecture.md#automatic-reload) for
timing, monitored files and status fields.

Use the builder to enable native file notifications. Replace `.watch()`
with `.poll()` for periodic checks. Dropping the engine stops its worker.

```rust
use codel::Engine;
use std::time::Duration;

fn main() -> codel::Result<()> {
    let engine = Engine::builder()
        .repository("examples/risk/risk-pricing")
        .watch()
        .debounce(Duration::from_millis(500))
        .poll_interval(Duration::from_secs(5))
        .build()?;
    println!("{:?}", engine.reload_status());
    Ok(())
}
```

For an explicit bindings path or a custom provider, use `open_files` or
`open_for_provider`, then attach `.with_reload(config, root)?`.
