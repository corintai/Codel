# Codel Rust SDK

Use the [`codel` package](../../packages/codel-sdk-rust/) in this checkout or install a published version with
`cargo add codel`. The SDK embeds the product metadata in `codel::VERSION_JSON`. The [architecture](../architecture.md)
describes the host boundary. Load once and share the immutable policy across requests.

Read the offline language manifest with `codel::spec::get("versions.json")`.
Iterate `codel::spec::FILES` for all paths and UTF-8 documents in the crate's
`spec/` directory.

```rust
use codel::{Policy, Unbound};
use std::path::Path;

fn price() -> codel::Result<codel::Value> {
    let policy = Policy::load(Path::new("examples/policies/risk"),
                              "registry.yaml", "input-schema.yaml")?;
    let facts = serde_json::json!({"operation":"credit.rate","grade":"B","term_months":24});
    policy.execute(facts, 1767225600, &Unbound)
}
```

For raw request JSON, call `policy.parse_facts(bytes)?` before execution.
It checks duplicate keys and number tokens against the [input contract](../../spec/0.1/context.md#facts-and-results).
If another parser supplies an already rounded JSON value, the SDK cannot
recover the original digits. Check those tokens in the host decoder.

`validate` checks one source. `resolve` reads the Registry closure. `check_sources`
can check editor files in memory and compile a Registry with an input contract.
Check the returned `linked` flag and `policy` separately. `Policy::from_sources`
accepts a closed map of source labels and text. Missing imports fail without a
filesystem fallback. `Policy::revision` identifies the source and contract bytes.
After compilation, `policy.warnings()` returns the [authoring suggestions](../guides/policy-authoring.md#advisory-checks)
for that revision. A clean policy returns an empty slice.

## Database-backed resource configuration

With the `runtime` feature, use `ResourceConfig` for both files and database
documents. Inspect the contracts before activating the providers.

```rust
let config = codel::ResourceConfig::from_value(&document)?;
let catalog = config.catalog();
policy.check_catalog(&catalog)?;
let runtime = codel::Runtime::from_resources(config, base)?;
policy.check_runtime(&runtime)?;
```

For a file, use `ResourceConfig::from_file(path)?` and pass its parent
directory as `base`. For a runtime home, `home.resources_path()` selects
`resources.yaml` and `home.resources()?` decodes it without connecting.

For an optional [live SQL schema check](../runtime/connectors.md#check-sql-schemas)
before activation, call `config.check_sql_schema(None)?` for all SQL sources
or `config.check_sql_schema(Some("scenario_sqlite"))?` for one provider.

For multi-tenant hosts, use `Repository::from_resources_with` to review the
compiled policy and restrict grants before connector initialization.
`Runtime::from_value_with` accepts the same indexed host view independently of
a policy. The callback receives unresolved references and returns the
tenant's `RuntimeContext`. Its default grants no Action deliveries.

```rust
let repo = codel::Repository::from_resources_with(
    policy, base, document,
    |_, config, _| {
        config.restrict_capabilities("device_screening_memory", &[codel::Capability::List])?;
        Ok(codel::RuntimeContext::default())
    },
)?;
let catalog = repo.runtime.catalog();
repo.policy.check_catalog(&catalog)?;
```

A database-backed application can fetch a new trusted row inside
`Engine::with_loader` and return the repository, catalog and row revision
as a single snapshot. Call `reload()` after publication. See the
[fully in-memory reload test](../../packages/codel-sdk-rust/tests/runtime_catalog.rs) for a rejected
candidate and a pinned request. For immutable JSON plus on-disk policy
files use `Engine::open_document`.

For a separate directory use `Engine::builder().repository(root).home(dir).build()?`.
To opt into CLI environment defaults, pass `RuntimeHome::resolve(None)?.root()`
to `home`. Ordinary SDK handles do not discover personal or policy-local
resource files. The explicit trusted `Repository` APIs below retain their packaged
repository behavior.

## Providing data

Enable the `runtime` feature to use the [standard runtime](../runtime/README.md).
This includes SQLite and HTTP/HTTPS. Select individual
[connectors](../runtime/connectors.md#build-selection) or `all-connectors`
to add optional drivers. Every connector feature enables `runtime`.
For remote storage, select `file-s3`, `file-gcs`, `file-oss`, `file-sftp` or
`file-hdfs`. Each enables the runtime. `remote-files` selects all five.
See [file locations](../runtime/connectors.md#file-locations) for credentials
and endpoint settings. A build with just `runtime` reads local and HTTPS
files without pulling in OpenDAL.
Load an entire trusted directory with `let repo = codel::Repository::load(root)?;`.
This resolves the unique Registry, input schema, imports and optional
`resources.yaml`. Call `repo.policy.execute(facts, now, &repo.runtime)?`.
Use [`Repository::load_with`](../runtime/resources.md#trusted-resource-configuration)
for application authorization before opening resources. Packaged deployments
can call `Repository::from_sources_with` on the captured files.
For compilation alone use `Policy::load_repository(root)`. For a separate
resource file use `policy.runtime(path)?`.
Use `record_runtime` for a tape that also includes verified source timestamps.

Pass a synchronous `Provider` or a thread-safe closure to `execute` or `record`.
For a read, `Call.id` names the policy declaration and `Call.binding` carries its `from` asset. The host resolves this asset within its permissions. Use a blocking worker
when integrating with an async service. The caller supplies UTC Unix seconds.
See [the scenario providers](../../packages/codel-sdk-rust/tests/scenarios.rs) for complete examples.

| Call kind | Successful response |
|---|---|
| `feature` | Bound rows such as `{"timestamp":"occurred_at","rows":[{"uid":"u","occurred_at":90}]}` or a tagged aggregate such as `{"timestamp":"occurred_at","aggregate":"COUNT","value":6}` |
| `lookup` | Object with `found` and the selected `value` when found |
| `list` | Collection of entries or an authoritative Boolean match |
| `service` | For `{operation, params}`, return `status` and a decoded `body` with logical field names. Custom hosts must enforce the Catalog signature and parallel permissions. See [typed fields](../../spec/0.1/service.md#typed-response-fields). |
| `model` | Object with the declared output fields |
| `graph` | `complete` and, on complete coverage, `count` |
| `state` | `found`, plus `value` and an opaque `revision` for an existing record |
| `commit` | Return `{"committed":true}` only after checking all observed baselines and applying the batch. Return an error on conflict or uncertainty. |

The host owns data access, credentials and persistence. A decision returns
action intents. The host chooses whether to act on them. SDK results include
internal reasons and must be filtered before public display.

For in-memory collections, construct a `StaticList` once. Pass the Catalog
List's `match_type` and the query key to `matches`. Record the resulting Boolean.
Inspect the planned filters, dimension, projection and window with
`policy.feature_query(id)`. Use `policy.runtime(path)` or call
`policy.check_runtime(&runtime)` before executing a policy with SQL events.
This compiles the physical templates for that policy and provider.

For a row response, copy `timestamp` from the binding for `Call.binding`,
including when `rows` is empty. Use the same field for every Feature on
that source. The record retains the binding for replay. A bare row array
lacks this information and fails with `E_BINDING`. When migrating older
records, recover the field from the historical binding before replay.

When a source declares a numeric field, include its `input_type` in row
responses, especially for a `NUMBER` column whose samples are all integers.
For example, `{"timestamp":"at","input_type":"NUMBER","rows":[{"uid":"u","at":90,"amount":2}]}`
preserves a floating result for `MIN`. A resolved Catalog supplies this
type for offline runs. A provider returning a tagged aggregate must honor
every filter, dimension and time bound as well as the
[result types](../../spec/0.1/feature.md#aggregate-result-types) and
[precision rules](../../spec/0.1/feature.md#precision-and-rounding).
If native arithmetic cannot satisfy the contract, return the bound rows
for Codel to compute or reject the binding with `E_BINDING`.

A successful Lookup miss, missing member, stored null or empty Temporal
result yields null. Propagate errors directly. The Pipeline decides how
to handle an absent value.
Providers must honor `Call.as_of` and report `E_AS_OF_UNAVAILABLE` when they
cannot reproduce historical visibility.

## State commit failures

A conflict returns `E_STATE_CONFLICT` with no writes. For `E_STATE_COMMIT`,
the diagnostic distinguishes a commit that was never attempted, an explicit
rejection and an unknown outcome. If the message contains `commit outcome unknown`,
reconcile with the store before retrying. A timeout can occur after a successful
write. The engine withholds the decision and does not retry the commit.

## Replay

For [synthetic provider suites](../examples.md#run-the-examples-locally),
use `Fixtures::parse(bytes)` and `suite.verify(&policy, &facts, &expected, None)`
to check the baseline and named cases. Use `suite.record(&policy, facts,
None, Some("manual review"))` to inspect one case in the transfer example.
All three fixture recording methods return a replayable rejection for
invalid effective fields. Only verification checks the case expectations.
The offline provider resolves replies by resource and operation. It never
loads live resources.

`Policy::record` captures facts, evaluation time, ordered provider interactions,
the execution trace and the decision or error. Protect the entire record as
sensitive data. `Policy::replay` requires the same revision, uses recorded responses
and never invokes a live provider. An inconsistent replay yields `E_REPLAY`.
Authenticate stored records separately if tamper resistance is required.

### Reusing input across simulations

For numeric input rejections, `rejected_facts` maps numeric fields to
their original JSON text, including enclosing objects and arrays.
Use `Fixtures::record_json` to apply case overrides to raw JSON before
decoding numbers. Case overrides replace entire fields. If the request
was already decoded, `Fixtures::record_with_source` checks inherited
fields against the supplied JSON.
Decoded `facts` may contain rounded values or null on overflow.
`numeric_facts` preserves fractional digits that round to an integer and
integer tokens wider than the decoder's integer types. This allows the
next candidate to validate the original digits even after an intervening
STRING rejection. JSON callers recording decoded values can supply the original
request through `Policy::retain_record_numbers`. Replay checks these
optional maps against `facts`. Preserve and protect them like the request.
Records produced by `simulate_record`, `compare_record` and
`compare_record_strict` retain the evidence for the next comparison.
For example, a fractional input rounded to 100 by two NUMBER policies
still fails a subsequent INTEGER contract.
Older Records cannot recover digits already lost during decoding.

When recording with `Policy::with_catalog`, keep the snapshot identified by
`record.catalog_revision`. Use `with_catalog` with that snapshot before
replay and on both policies before `compare_record`. Both policies must
use the same snapshot even for historical records without a revision pin.
Rebinding and live runtime checks use the original source declarations.
Replay a live `record_runtime` recording with the original policy or its
matching Catalog. Live recordings include the List match mode, Model
output fields and State value type when uniquely determined. Only a
Catalog can validate these fields against the provider contract. Keep
the original snapshot for older calls that only carry source declarations.

Live Records can include `action_types`, keyed by Action ID and parameter
name. This contains only scalar types checked while evaluating routed
intents. Baseline replay can reconstruct a dynamic type error from those
types without contacting a destination. A bound signature takes precedence.
A conflicting signature or inconsistent result fails replay. Older Records
without these fields still deserialize. Preserve the original contract for
historical failures that lack type evidence.

When comparing versions, bind the candidate's own contract. The candidate
never inherits a type from the baseline Record. Identical source and Catalog
revisions allow reuse of a baseline result only when the effective Action
declarations also agree with each other and the recorded signatures.

Frozen query calls include `args.timestamp` and, where known,
`args.input_type`. Live providers should return the same fields on rows
and pushed aggregates. A failed runtime query records them in the call
arguments. A pinned legacy Record can recover missing query metadata
from its exact Catalog. Replay older unpinned aggregates or failures
without timestamp evidence only with the original unbound policy.

Use `Policy::record_with` to set `ExecutionLimits` and disable trace events while
retaining the observations needed for replay. Defaults allow 1,000,000 expression
node evaluations and 1,024 provider calls per request. Replay uses the same budgets.

Use `execute_batch(requests, as_of, provider)` for results in request order.
With a [model-service binding](../runtime/connectors.md#http-model-service),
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

When a callback wraps a Runtime, first call
`let bound = policy.with_runtime(&runtime)?;`. Use `bound` for the wrapped
provider, `start`, and async calls. A closure exposes only the calls it
forwards. Binding the policy preserves the checked Action parameter types
before a State commit even when the callback has no validation hook.
The policy returned by `Repository` already carries these types.

Use `execute_with_async_provider(facts, as_of, |call| async move { ... })`
for asynchronous I/O on any executor. With Tokio time enabled, `execute_until`
also accepts an absolute deadline before the provider. A shorter Service
timeout marks the call `FAILED` and writes null. Request expiry stops further calls.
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
State writes or Service operations without a parallel read requirement are rejected. Results stay in request
order. Within a request, only explicit parallel groups allow overlapping calls.

`compare_record` verifies the baseline and simulates the candidate offline.
`simulate` accepts trusted recorded observations. Missing calls return
`E_INCOMPARABLE`. Neither API accepts a live binding.

Use `Policy::simulate_strict` for an observation array or
`Policy::simulate_record` for a Record when conflicting repeated replies
must stop simulation. Neither verifies the original result.
`baseline.compare_record_strict(&candidate, &record)` first verifies the
baseline, requires the same Catalog revision and can reuse a verified
positional replay for an identical candidate.

For a single row with diagnostics, call
`plan.compare_record(&record, || false)`. The closure may return true to
cancel the comparison. This returns the same comparison as a Record row
in a batch, including consumed observation indices, without building a
dataset report.

For independent Record batches use `codel::backtest::run`. Supply an
iterator of `codel::Result<backtest::Row>` with unique IDs, in input order.
Validate the dataset before calling the runner. The following example
assumes compiled policies and a prevalidated iterator named `rows`.

```rust
use codel::backtest::{self, Plan};

let plan = Plan { baseline: &baseline, candidate: &candidate };
let reports = backtest::run(plan, rows, |pair| {
    // Write to private storage. Return an error to abort publication.
    save_comparison(pair)
}, |written| report_progress(written), || cancelled())?;
```

Each pair includes paths, Rule hits and consumed observation indices.
Ambiguous replies give `missing` and `E_INCOMPARABLE`. An inconsistent
baseline aborts with `E_REPLAY`. Discard the sink prefix on any run
error. On success, `reports` contains summary, transitions and coverage.
The [CLI](../cli/backtesting.md#backtest-independent-records) provides
JSONL preflight validation and atomic publication.

### Supplemented Records

During preparation, pass the SDK a resolver over frozen data. The SDK
replays the baseline and issues only eligible, unrecorded candidate reads
to the resolver. Given a verified `record`, a request ID and a snapshot,
return `Ok(None)` for unknown evidence. Preserve observed provider errors
in `FrozenReply.response`. Pin the source ID, snapshot digest and derivation
version outside the run. The host must verify visibility and completeness
at the original cutoff, including any data used for pushed aggregates.

```rust
use codel::backtest::{self, FrozenReply, Plan, Source};

let plan = Plan { baseline: &original, candidate: &candidate };
let observations = backtest::prepare_supplement(plan, &record, false, |call| {
    // Match the full typed call, including arguments, declaration and time.
    Ok(snapshot.lookup(call)?.map(|entry| FrozenReply {
        source: Source::Historical,
        source_id: entry.snapshot_id,
        available_at: Some(entry.available_at),
        response: entry.response,
    }))
})?;
let line = serde_json::json!({
    "schema_version": 1, "kind": "supplement", "id": request_id,
    "observations": observations
});
```

Write one such line per supplemented ID for the CLI. For embedded runs,
preflight the whole dataset, check unique IDs and validate each entry with
`Supplement::validate_for_plan`. Paired Events and supplements reject a bare
List, Model or State declaration when the policies resolve it differently.
For policies bound with `with_runtime`, preparation exposes each binding's
List match mode, Model output fields and State value type to the resolver.
Feature queries also carry the source timestamp field and, when applicable,
the input type. Preserve these details in frozen evidence. Validation and
continuous State initialization use the same types as `with_catalog`. The
resolver can share one position for equivalent reads across policies.
Use distinct positions when the resolved contracts differ.
Pair each Record with its ordered entries in a
`SupplementedRow`. Pass an empty vector for an omitted ID. Use
`backtest::run_supplemented(plan, options, rows, sink, progress, cancelled)`
with `SupplementOptions::default()` for one worker and historical reads
only. The cancellation callback must be thread-safe. Only preparation
receives the resolver. Comparison consumes frozen inputs and preserves
the original Record. See the [evidence contract](../domains/backtesting/design.md#p2-a-evidence-reporting).

## Independent Events

Use `backtest::EventPlan::new(&candidate)` for a single policy. Set
`plan.baseline = Some(&original)` to simulate a pair. Use one plan for
preparation, validation and execution. Both sides have separate evaluation
budgets, inputs and State. The default is strict input validation.
`InputMode::Project` selects declared fields recursively on each side.

For each request, call `prepare_event_observations(&plan, &facts, as_of,
resolve)` if you need to build the observation array. The resolver takes
`(&Call, usize)` with a zero-based occurrence per exact Call per side.
Return `Ok(None)` if the frozen source cannot establish visibility at
that time. Otherwise return `Ok(Some(EventReply { position, matching,
reply }))` with a stable request-wide source position and a `FrozenReply`.
Use `Matching::Ordered` unless a deterministic historical read qualifies
for [snapshot matching](../domains/backtesting/design.md#matching-event-observations).

Freeze the rows, enforce unique IDs and call `EventRow::validate(&plan)`
on each before starting. Pass an iterator of `Result<EventRow>` to
`backtest::run_events(plan, rows, sink, progress, cancelled)`. The sink
receives `&EventResult` in input order. Publish only on success.
The [CLI example](../cli/backtesting.md#backtest-independent-events)
shows the versioned file envelope.

## Continuous Events

For ordered State simulation, set `EventPlan.workers` to one. Choose an
explicit `InitialState`, omit State observations and call
`backtest::run_continuous`. Follow the [preflight and isolation rules](../domains/backtesting/roadmap.md#p3-continuous-state).
The [CLI example](../cli/backtesting.md#backtest-continuous-events)
shows how the first two decisions affect the third.

## Snapshots and hot reload

These examples use the [device policy](../../packages/codel-sdk-python/examples/runtime-home/policy/)
and its [in-memory List binding](../../packages/codel-sdk-python/examples/runtime-home/config/resources.yaml).
Enable the `runtime` feature and run from the checkout root. The engine validates every required resource at load time.

```rust
use codel::Engine;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let engine = Engine::builder()
        .repository("packages/codel-sdk-python/examples/runtime-home/policy")
        .home("packages/codel-sdk-python/examples/runtime-home/config")
        .build()?;
    let pinned = engine.snapshot();
    let published = engine.reload()?;
    println!("{} -> {}", pinned.revision(), published.revision());
    let facts = serde_json::json!({"device":"device-7"});
    println!("{}", pinned.execute(facts.clone(), 1767225600)?);
    println!("{}", engine.execute(facts, 1767225600)?);
    Ok(())
}
```

Keep one engine per independent deployment. Enable the `runtime` feature for
repository resources. Use `Engine::open_files` to select an explicit entry,
contract or resource path. To supply a host provider, open with
`Engine::open_for_provider(root, entry, input)` and execute through
`pinned.policy.execute(facts, as_of, &provider)`.

For custom deployments, `Engine::with_loader` passes a scoped
`CompilationCache` to the host. Use `cache.load_with` for a directory or
`cache.from_sources_with` for a closed package. Both rerun the binding validator
on every load. `reload_if` checks a host precondition before loading.
`ReloadError::Busy`, `Stale` and `Invalid` preserve the previous snapshot.
See [snapshot lifetime](../architecture.md#snapshots-and-hot-reload).

## Automatic reload

The default is `manual`. Use `watch` for filesystem notifications or `poll`
for periodic checks. A failed update leaves the current policy active.
See [automatic reload](../architecture.md#automatic-reload) for
timing, monitored files and status fields.

Use the builder to enable native file notifications. Replace `.watch()`
with `.poll()` for periodic checks. Dropping the engine waits for the reload
loop to stop. On macOS, native file notification cleanup can finish in the
background after the worker releases the policy.

```rust
use codel::Engine;
use std::time::Duration;

fn main() -> codel::Result<()> {
    let engine = Engine::builder()
        .repository("packages/codel-sdk-python/examples/runtime-home/policy")
        .home("packages/codel-sdk-python/examples/runtime-home/config")
        .watch()
        .debounce(Duration::from_millis(500))
        .poll_interval(Duration::from_secs(5))
        .build()?;
    println!("{:?}", engine.reload_status());
    Ok(())
}
```

For an explicit resource path or a custom provider, use `open_files` or
`open_for_provider`, then attach `.with_reload(config, root)?`.

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-22 | Describe runtime binding and replay of Action parameter checks. |
| 2026-12-22 | Explain strict simulation and single-row comparison. |
| 2026-12-19 | Centralize the Codel Rust SDK reference. |
