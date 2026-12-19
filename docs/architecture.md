# Codel development kit architecture

## Background

The [specification](../spec/README.md) defines the language. The
[Rust packages](../packages/README.md) implement the compiler, evaluation,
replay, embedded API and command-line tool. The design also describes release
requirements and language bindings. The project
uses the [Apache License, Version 2.0](../LICENSE).

### Why use a declarative decision language?

Consider a request to lower the risk score at which a transfer needs
identity verification. A reviewer needs to know which transfers will now
trigger a call, what happens if verification fails and which customers
will be asked for proof. In the [transfer policy](../examples/policies/fraud/pipelines/transfer-verification.yaml),
the call condition and the decision rows appear together. If the host
decides when to call and the policy decides when proof is required, a
change to one threshold can leave some transfers without the evidence
the other check expects.

Codel makes those decisions explicit. Authors declare conditions,
dependencies, evaluation order and intended outcomes. An AI agent can
propose a change against the input schema and existing declarations.
Reviewers can see which conditions, calls and [Action intents](../spec/0.1/action.md)
change together. The same policy supports three checks.

- **Before execution**, the compiler follows imports and checks references,
  types and [control flow](../spec/0.1/overall.md#static-checks). For example,
  it can reject a rule that treats a partial [graph traversal](../spec/0.1/graph.md#traversal-and-coverage)
  as a reliable count. This catches the mistake even if every test case
  supplies a complete traversal.
- **During testing**, the team can supply known inputs and provider replies
  and check both the outcome and the calls made. The [login cases](../examples/test/fraud/account-takeover/fixtures.json)
  check that a blocked device is declined without querying login history.
  Checking the outcome alone would miss an unnecessary query.
- **After execution**, a [trace](../packages/codel-engine/README.md#trace-and-replay)
  shows which branch ran. Replay uses the original policy and recorded
  observations to reproduce the decision without repeating external calls.

The engine runs the compiled policy without an AI agent in the request
path. The compiler can check that an Action receives the declared
parameters. A business reviewer still needs to decide whether the policy
should request that Action for a particular customer.

### When are request facts enough?

A dedicated language is useful when a team needs to review, test or
release decision changes independently of application code. For a stable
check that always changes with the application, keeping it in the host
can be simpler. Even when a team adopts Codel, it can keep all data
preparation in the host. An agent can change the [pricing tiers](guides/policy-authoring.md#3-add-a-pricing-tier)
using just the supplied grade and term. No external resource is required.

The key question is **who controls the definition and timing of each
input?** If a shared feature store owns a metric and supplies it with the
request, the policy can consume it as a fact. If the policy author needs
to [change the time window](guides/policy-authoring.md#changing-a-threshold-or-a-window)
or decide when to request verification, declaring that dependency makes
it part of the same review. The host still controls [provider access](#provider-configuration).
A declaration alone cannot grant access or supply missing data.

Consider a transfer with a risk score of 0.75. The original policy
approves it without calling the verification service. Lowering the
threshold from 0.80 to 0.70 in both the call condition and the approval
row sends that transfer for verification. With a simulated identity
mismatch, the new policy declines it. This test checks the new branch.
The original recording has no verification reply, so it cannot tell us
whether that customer would actually have failed verification. The
[backtesting design](domains/backtesting/design.md) explains how to
report gaps in historical evidence.

## Goals

Applications should be able to embed Codel, build a decision service or
access one over the network. All entry points should agree on decisions
and diagnostics for the same policy, facts and provider responses.

## Scope

| Component | Responsibility |
|---|---|
| **Codel** | Defines versioned syntax, semantics and conformance cases. |
| **Codel Compiler** | Parses sources, resolves imports, checks types and control flow, and compiles policies. |
| **Codel Engine** | Executes compiled policies and implements all semantics of each released version, including external calls and failures. |
| **[Codel Runtime](../packages/codel-runtime/README.md)** | Implements the standard Provider, resolves trusted bindings, runs connectors and verifies data freshness. |
| **Codel SDK** | Lets developers integrate Codel into their applications through language-specific APIs. Use Rust, Java, Python, Go or TypeScript. |
| **Codel CLI** | Provides a command-line interface to the SDK for policy validation, import resolution, compilation, execution, testing and decision explanations. |

## Proposal

The [Cargo workspace](../Cargo.toml) includes the C ABI and a separate scenario test package.
`codel-lang` supplies the syntax tree and shared types to `codel-compiler`
and `codel-engine`. The Rust SDK coordinates compilation and execution.
The CLI and the other language SDKs call that same Rust API.

### Deployment options

An application can run policies in-process through the SDK. For a network
API, you can build your own decision service with the SDK or use
[Corint Decision](https://corint.ai/platform/corint-decision). Both services
sit outside the Codel development kit.

```mermaid
flowchart TB
    Client[Service client] -->|API| Custom[Your decision service]
    Client -->|API| Corint[Corint Decision]
    App[Application] --> Bindings
    RustApp[Rust application] --> SDK
    Custom --> SDK
    Corint --> SDK
    subgraph Codel[Codel development kit]
        Bindings[Java, Python, Go or TypeScript SDK] --> FFI[C ABI] --> SDK[Rust SDK]
        CLI[Codel CLI] --> SDK
        SDK --> Compiler[Codel Compiler]
        SDK --> Engine[Codel Engine]
        Compiler --> Lang[codel-lang]
        Engine --> Lang
        Engine --> Providers[Provider interfaces]
        Runtime[Codel Runtime] -. implements .-> Providers
        Runtime --> Drivers[SQL, Redis and HTTP connectors]
        Runtime --> Inference[HTTP model client or local worker]
        SDK --> Runtime
    end
    Connectors[Host-provided connectors] -. implement .-> Providers
```

Building, testing and using the SDK must work without a private checkout,
service account or running decision service.

## Codel SDK

The SDK is the primary integration point for application developers.
The SDK supports Rust, Java, Python, Go and TypeScript. Each API should
follow its language's conventions for types, errors and provider registration
while preserving the same Codel behavior. The [Rust SDK](../packages/codel-sdk-rust/)
uses the crate name `codel`. When an application loads policy source,
the SDK validates the source, resolves imports and compiles the policy.
Only successfully compiled policies reach the engine.

| Operation | What the caller supplies | What the SDK returns |
|---|---|---|
| Validate and resolve | Policy sources, an import root and any input schema | Diagnostics with source locations and a resolved resource graph when available |
| Compile | A complete policy and its input contract | A reusable compiled policy or compilation diagnostics |
| Configure | A compiled policy and application-provided bindings | An engine ready to evaluate requests |
| Execute | Request facts and context | The decision defined by the language version, or a structured error |
| Test | A policy, sample requests, controlled providers and expected outcomes | Per-case results and differences from the expected decisions |
| Explain and replay | A trace or the policy, input and recorded provider observations | A decision explanation or a reproduced evaluation |

### Snapshots and hot reload

Use a fixed `Policy` for one version or open a long-lived `Engine` for one
publication unit. The Rust SDK implements the lifecycle for all bindings.
Opening an engine compiles the initial policy. Evaluation reads a snapshot
without scanning files. Explicit `reload` works in every mode. Use an
immutable package and change its manifest atomically when several files
must become visible together. Debouncing alone cannot guarantee that a
multi-file update is complete.

| SDK | Open | Pin a fixed version | Read current revision | Reload |
| --- | --- | --- | --- | --- |
| Rust | `Engine::open(root)?` | `engine.snapshot()` | `engine.revision()` | `engine.reload()?` |
| Python | `Engine(root)` | `engine.snapshot()` | `engine.revision` | `engine.reload()` |
| TypeScript | `new Engine(root)` | `engine.snapshot()` | `engine.revision` | `engine.reload()` |
| Java | `new Engine(root)` | `engine.snapshot()` | `engine.revision()` | `engine.reload()` |
| Go | `codel.Open(root, nil)` | `engine.Snapshot()` | `engine.Revision()` | `engine.Reload()` |

On reload, the SDK checks the entry label, input contract and SHA-256
fingerprints of every resolved source. Matching programs are reused.
Native bindings are prepared and validated again even on a cache hit.
When the application owns external calls, pass a provider when opening the
engine (Rust uses `Engine::open_for_provider`). Standard SDK engines use only explicitly supplied bindings. A policy revision identifies
source and contract bytes. Changing a connector alone can change behavior
without changing that revision. The cache is local to an engine and retains
the programs of its current deployment. It stores no decision results.

A single writer prepares the candidate while readers keep using the active
snapshot. A second concurrent reload reports busy. A failure leaves both
the previous cache and snapshot active. Successful publication switches
policy and runtime together. An execution, batch or suspended continuation
keeps its original version. Pin a snapshot to use one version across several
calls. Close it separately in each non-Rust SDK. Pins survive engine closure.
A snapshot fixes resource bindings, not the data returned by live services.

A Rust host can use `Engine::with_loader` to assemble multiple policies,
resource grants and deployment metadata as a single snapshot. The loader
receives a scoped `CompilationCache`. The host supplies deployment checks to
`reload_if` and controls tenant routing and rollout. The SDK publishes the
complete candidate only after the loader succeeds.

#### Local CLI daemon

On Unix, separate shell calls can share a compiled policy through a local
daemon. The first eligible command starts it on demand. The client sends
the command and working directory over a Unix domain socket in a private
directory owned by the current user. The daemon opens no TCP listener.
Each worker pins the policy version for the full request. A new snapshot
can replace it while an earlier request finishes.

Try the following in an empty working directory with the built CLI on
your PATH.

```sh
codel init -p demo
codel execute -p demo --with-revision
codel test -p demo
codel daemon status
codel daemon reload
codel daemon stop
```

- `codel daemon start` starts an empty daemon or reports the current instance.
  `status` and `stop` never start one. The next eligible command after a stop
  starts a new instance. An idle instance exits after 15 minutes.
- `compile`, `lint`, `test`, `explain`, `replay` and `execute` in its default
  `RETURN_ONLY` mode share the cache. Use `--no-daemon` for a single call
  or `CODEL_NO_DAEMON=1` for a script. Other commands, including explicit
  Action simulation and dispatch, run in the calling process. Non-Unix
  clients use the single-process path.
- Standard results and structured errors keep the same format. Add
  `--with-revision` to an eligible command to get a JSON object containing
  `revision` and `result`. The revision belongs to the pinned policy. A later
  `daemon status` can already show a newer revision.
- The cache holds the 32 most recently used combinations of canonical policy
  directory, Registry selection and input schema path. The daemon checks
  content digests of tracked files every two seconds and before each request.
  Changes to the Registry, imports or input schema trigger an SDK reload.
  On failure the command returns a diagnostic until the source is fixed.
  Status shows the last compiled revision, the error code, cache hits and
  reload attempts. An earlier request can still finish on its pinned version.
- Each request reads its own facts, fixtures, expected results and records.
  A snapshot can reuse its latest live runtime while the binding path and
  bytes match. A binding edit takes effect on the next live request.
  `daemon reload` refreshes cached policies and discards prepared runtimes.
  Use it after replacing a file referenced by an unchanged binding.
- Use the same CLI build, runtime home and environment for successive calls.
  Different builds, homes and environment fingerprints get separate instances.
  Shell bookkeeping variables (`PWD`, `OLDPWD`, `SHLVL`, `_`), `CODEX_TOOL_CALL_ID`
  and `CODEL_NO_DAEMON` are excluded from the fingerprint. Keep trusted
  connector credentials out of these variables. Processes running as the
  same user share the local trust boundary.
- The client serializes the request before connecting. Each connection
  carries a four-byte big-endian length followed by up to 4 MiB of JSON.
  The daemon processes a complete message immediately, even if the client
  keeps its write side open. It monitors up to 64 incoming connections
  together. An incomplete request times out after three seconds without
  reaching an execution worker.
- Eight workers process requests with up to 64 more queued. A full queue
  returns `E_HOST_BUSY`. The client can retry a transient connection failure
  before sending. After sending starts, it never resubmits a request on
  a transport failure. Live execution can write State even when the client
  loses the reply.

#### Automatic reload

Each live engine can run one background worker. All SDKs share the Rust
implementation through the [native ABI](../packages/codel-ffi/README.md).

| Mode | Trigger | Typical use |
| --- | --- | --- |
| `manual` (default) | An explicit reload call | Coordinated releases |
| `watch` | Native filesystem events with periodic digest checks to catch missed events | Local policy editing |
| `poll` | Periodic digest checks | Network shares and mounted directories |

The default debounce window is 500 ms. The default polling interval is
5,000 ms in both automatic modes. The interval must be positive. Both
values are in milliseconds and can be at most one day. A watch registration
failure fails the open call. Choose `poll` where native events are unavailable.

The worker observes the Registry candidates, input schema, resolved imports
and applicable bindings file, including an explicit bindings path outside the
repository. Saving identical bytes or editing an unrelated file does not
publish a snapshot. Adding a missing import can repair a failed load. Once
a new snapshot is active, removed imports no longer trigger reloads. Use
manual reload for changes to environment variables or external services.

| SDK | Enable notifications | Read status |
| --- | --- | --- |
| [Rust](../packages/codel-sdk-rust/README.md) | `Engine::builder().repository(root).watch().build()?` | `engine.reload_status()` |
| [Python](../packages/codel-sdk-python/README.md) | `Engine(root, reload="watch")` | `engine.reload_status()` |
| [TypeScript](../packages/codel-sdk-typescript/README.md) | `new Engine(root, { reload: 'watch' })` | `engine.reloadStatus()` |
| [Java](../packages/codel-sdk-java/README.md) | `new Engine(root, new Engine.ReloadConfig("watch"))` | `engine.reloadStatus()` |
| [Go](../packages/codel-sdk-go/README.md) | `codel.Open(root, nil, codel.ReloadConfig{Mode: "watch"})` | `engine.ReloadStatus()` |

Status includes `mode`, `status` (manual, watching or polling), the running
`revision`, `attempts`, `last_reload_at` (UTC), `last_reload_success` and
`last_error` (a diagnostic code). The last three fields start as null. Failed
loads preserve the active revision. A corrected file triggers another
attempt. Closing the engine stops the worker and releases native watches.
Fixed policy handles never start workers.

A custom Rust loader tracks repository sources with `cache.load_with`. For a
release store, call `cache.track_file(&manifest)` before reading the pointer,
then use `cache.from_sources_with` for each immutable package. Attach the
worker with `engine.with_reload(config, &manifest)?`. Only the manifest
triggers automatic publication in this arrangement.

### Compilation and execution

The SDK delegates language checks to the compiler and evaluation to the engine.
The Registry's `codel` declaration selects the language for the whole
policy. Resolve all resources under that selection, including shared
dependencies. A complete policy without that declaration fails. Only
isolated resource checks may select a version through the SDK or CLI,
defaulting to `latest_supported`. Keep SDK and policy revisions separate.
Use the same [language diagnostics](../spec/0.1/errors.md) across bindings.
Preserve the operation with each code. Replay failures use the engine's
separate `E_REPLAY` diagnostic.
The host supplies one [evaluation time](../spec/0.1/feature.md#evaluation-time)
per request. The engine owns [trace recording and replay](../packages/codel-engine/README.md#trace-and-replay).
The SDK exposes tracing controls and replay to applications and the CLI.
Replay uses the recorded time, typed facts and ordered observations,
including Model predictions, without repeating external effects.
Use the same normalized Feature declarations for provider calls, catalog
inspection and replay. Preserve [query errors](../spec/0.1/feature.md#query-failures)
across SDK and native boundaries, even when a tool combines stages.

The [Codel CLI](../packages/codel-cli/) exposes validation, resolution,
compilation, execution, testing and explanation through this API.

### Built-in function design

A [built-in function](../spec/0.1/expression.md#built-in-functions) expresses
a decision over values already available to a policy. For example, the
[credit offer](../examples/policies/risk/pipelines/credit-limit.yaml)
uses `min` to cap the amount without a separate Rule and variable update.

Apply these criteria before adding a function.

1. Identify a recurring decision that is hard to express or review.
   Keep one spelling for each operation. Existing operators such as
   `starts_with` need no function aliases.
2. Give each call a fixed signature, a predictable result type and bounded
   work on its inputs. Preserve the compiler's checks for optional fields
   and conditional writes. Keep user-defined code, recursion and iteration
   outside the language.
3. Keep the function pure. It cannot read clocks, randomness, process
   settings, external systems or a machine locale. Argument expressions
   may trigger ordinary resource reads. Record and replay those reads
   in evaluation order. Test Unicode mappings when upgrading the engine.
4. Keep missing inputs, explicit nulls and provider failures distinct.
   A defaulting operation would need its own rules for presence proofs,
   skipped arguments and replay. Avoid adding it as an eager helper.
5. Leave input decoding, units, identity normalization and time-zone
   choices to the host. Use Features for history and windows, Lists for
   external membership and State or Actions for effects. A function such
   as `subset` works on the supplied arrays without enumerating a List.
6. Check the same boundary cases in compilation, execution and replay.
   Include exact integer limits, empty arrays and strings, and malformed
   provider data. Keep the CLI and language bindings on the shared engine.

## Resumable evaluation

Inline and host-driven requests use the same evaluator. The Rust core
suspends only at a provider boundary. The host owns I/O, timers and
scheduling. A continuation holds the request's evaluation state, local
results, budgets and staged writes. Resuming consumes it exactly once.
Drop a continuation to cancel future work. Reconcile any dispatched
commit whose outcome is unknown before retrying.

Independent read-only requests may be grouped by the Rust SDK. Each
contributes a call or a [parallel group](../spec/0.1/pipeline.md#25-parallel-reads)
per round. Correlate replies by request order and then by member order. A single request follows Codel short circuits and control
flow, with no speculative calls. [Recorded comparisons](../packages/codel-cli/README.md#compare-historical-records-offline)
run against a closed set of observations, without accessing a live connector.

The [backtesting design](domains/backtesting/design.md) extends this
approach to datasets. It assigns execution and per-request comparisons
to the SDK and file publication to the CLI. The caller prepares datasets,
manages jobs and interprets the business impact.

## Providers and production services

The standard runtime supports all six
[external resource kinds](../spec/0.1/overall.md#external-capabilities)
in an embedded application. The host chooses trusted configuration and can register custom
providers for additional sources. The CLI and native SDK bindings share the
Rust runtime. The Rust SDK also supports a driver-free build. A policy using only request facts can run locally without a
network service. A policy that uses external data needs bindings for the
operations it invokes.

The [provider registry](../packages/codel-runtime/README.md#named-providers)
resolves a logical asset name and required capability to a connector. The runtime
builds it for each deployment snapshot. It checks the required operations
before activation and authorizes live calls, including batch members and
State writes. An application can inspect the original references and the
normalized configuration before any environment or connector access.
The host remains responsible for approving the deployment and its credentials.

SQL Feature and List adapters prepare query templates at activation.
Each adapter resolves the database URL and initializes its pool or client
on the first query. Independent branches can therefore share a policy
while using different databases. An operator can run an explicit
[SQL schema check](../packages/codel-runtime/README.md#check-sql-schemas)
for one provider or require all declared query sources to pass before deployment.

List membership uses the Catalog key and the matching mode published by the host.
A Model or Graph call takes its parameters from the Pipeline and its signature
from the Catalog. This keeps the selected model, relation and target consistent
across callers. Each step still decides when to call and where to branch on a failure.
Features retain the policy's calculation. State IDs distinguish records even when
two counters share a store and key. Keep endpoints,
credentials, backend configuration and physical data paths in the host.
Normalize business units across requests and provider responses. Bindings
must implement the specified aggregation and null behavior.

For example, an embedded application can supply an in-memory blocklist while
a decision service binds the same List to a database. Codel Engine decides when
to query it, applies negation only to a successful result and propagates
lookup failures according to the [List contract](../spec/0.1/list.md). The standard runtime can perform the lookup from an inline array,
a file, a versioned SQL snapshot or an HTTP Provider. A skipped branch makes no request.

For a published [HTTP model](../packages/codel-runtime/README.md#http-model-service),
the runtime verifies the configured model identity at activation.
Under a read-only batch it groups predictions by binding after the engine
reaches them. It checks the returned inputs' digest, invocation ID and model
identity before exposing scores. The independent model service owns
publication, artifacts and inference. A local model binding still supports
embedded deployment.

When you build your own service, you control connector credentials, policy
deployment and rollback, authentication, resource isolation, request limits
and audit storage. Corint Decision manages these functions for its users.
In every deployment, the host decides how to act on returned intents.
The engine never performs those actions on its own. Hosts can opt into the
[Runtime dispatcher](domains/actions/design.md) for reliable delivery.
An [Action](../spec/0.1/action.md) intent can select one logical destination
using `to`. Its signature belongs to the destination. Only parameterized
return-only intents have a separate policy declaration. Providers subscribe via
`destinations` and receive the intent in configuration order when dispatch
is enabled. Omitting `to` keeps the intent in the result without delivery.
Output providers cannot supply data to the decision. This keeps the six
external resource kinds independent of how applications deliver results.

### Resource Bindings

**Resource Bindings** map logical resource IDs to providers. Operators
configure connections, resource contracts and delivery routes in
`bindings.yaml` or supply the same configuration from a database. For
example, a SQL provider can expose the `profiles` table as
`borrower_profiles`. The policy refers to `borrower_profiles` in `from`.

### Resource Catalog

The administrator decides which providers a deployment may use. Authors
and agents need to know which logical IDs and operations are available.
The **Resource Catalog** is a read-only description of the resources a
deployment exposes to policies. It lists logical IDs, fields, operations
and Action destinations. Operators keep control of the binding document.
Ordinary policy edits and formatting leave that document alone.

A provider publishes logical assets through the [binding contract](../packages/codel-runtime/README.md#binding-contract).
Runtime derives the catalog and a private routing index from the same
Resource Bindings. A policy uses [`from` and `to`](../spec/0.1/overall.md#external-capabilities)
to select assets. Its declaration IDs remain local to the policy. For
example, an agent can add a one-hour count alongside a five-minute count
using `from: login_attempts`. Both counts use the `aggregate` signature on
`feature_sources.login_attempts`. The operator publishes that source once
under the provider’s `feature_sources` in the bindings.
Adding a second count requires no binding change.

The [examples](examples.md#domain-policies) name providers after connections
such as `scenario_sqlite`. Resource IDs such as `login_attempts` keep the
same meaning if an operator moves the data to another database.

The [CLI](../packages/codel-cli/README.md#runtime-home-and-resource-catalog) reads a
file. An embedded host such as Decision can select a JSON object and its
revision from its own database by tenant and environment. Both paths use
the same typed bindings and generate the catalog in memory. The CLI refreshes its home catalog on
demand and keeps exported snapshots independent of the bindings. The
[database example](../packages/codel-sdk-python/examples/runtime-home/decision.py) uses one policy
and two tenants whose device lists disagree.

1. Select one trusted configuration revision. Apply the host's grants before
   sharing the [Resource Catalog](../packages/codel-runtime/README.md#resource-catalog).
   Keep each tenant's snapshot and permissions together.
2. Compile independently. Optionally check the policy against a frozen
   catalog. This catches a missing provider or a denied operation offline.
   A catalog cannot grant access, prove data freshness or verify a live
   connection. Activate the candidate with the actual bindings.
3. Publish the policy, runtime, catalog and host revision together. On a
   failed refresh keep serving the previous snapshot. A host with a database
   can use `Engine::with_loader` and `reload` on configuration publication.
   A file watcher cannot observe database updates.

Track the policy revision, catalog revision and host's binding revision
separately. A list update can change a decision while leaving the policy and
catalog unchanged. Preserve the recorded observations for exact replay.
Use a separate catalog for each distinct set of grants.

#### Contract publication

The operator must publish [logical contracts](../packages/codel-runtime/README.md#logical-contracts)
inline under each resource ID. One subscriber defines each Action destination
and any other subscribers refer to it by name with `{}`. The resource group
determines the type. The runtime validates contracts before publication. This lets a single SQL provider expose a lookup on one table
and a windowed count on another. An Action with multiple subscribers
also has a single contract. A policy author can check the parameters
without learning how many subscribers will receive the intent.

Resource Catalog v12 uses the same seven [groups](../spec/0.1/overall.md#external-capabilities)
as bindings. The provider list stays private. The runtime merges authorized
entries by group and logical ID and omits empty groups. Each entry contains
its signature directly. For State, the published `capabilities` reflect
the intersection of provider and host permissions. For Services the runtime
adds `read_only` to each allowed operation. A denied operation loses its entire signature. A denied key
removes the lookup that depends on it. Changes to visible contracts
change the catalog revision. The
[policy checks](../spec/0.1/contracts.md) use the request schema and the
compiled flow of values through each caller. Activation rechecks declared
contracts. Action simulation and dispatch check delivery separately.

#### Describing Feature sources

Use a feature source's `description` to explain what one record represents. For a
view, describe the result of the join or aggregation. A feature source description
takes precedence over the provider description. If both are absent, the
catalog omits the description.

Use double quotes around every `description` value in `bindings.yaml`,
including provider, resource and column descriptions. This keeps text
such as `"Status: pending #1"` intact. Escape embedded double quotes
as `\"`. Existing unquoted YAML strings remain valid.

For SQL sources, put all queryable field names under `fields`. The long form requires
both `type` and a nonblank `description`. Include units, timestamps and
status meanings where they affect a decision. A short type such as
`account_id: STRING` is also valid and publishes only the type.

```yaml
feature_sources:
  fund_reservations:
    table: reservations
    timestamp: event_timestamp
    aggregate: {dimensions: [account_id], methods: [SUM]}
    description: "One hold on an account per row."
    fields:
      account_id: STRING
      amount_cents:
        type: INTEGER
        description: "Amount reserved in cents"
      status:
        type: STRING
        description: "A pending hold still counts against the account limit"
      event_timestamp:
        type: INTEGER
        description: "Time of the hold in UTC Unix seconds"
```

The provider binds one [event time](../spec/0.1/feature.md#event-time)
per logical source. The Catalog publishes that choice with the source.
Other time columns can stay on the same table. Changing the selection
changes the Catalog revision without rewriting any policy.

Use the same logical types in bindings and the catalog. Declare all columns the policy needs,
including lookup keys, grouping dimensions, filters and window timestamps.
For a JSON snapshot, describe the fields of each logical record. The
runtime reads these declarations without inspecting the database.

Only columns permitted by the SQL grants appear in the catalog. Columns
used for the host's row scope stay private. The same rules apply to their
descriptions. Treat every published description as public text and keep
credentials and private identifiers out of it. A change to a visible
description changes the catalog revision. See the [Risk example](examples.md#domain-policies).

### Provider configuration

The host supplies a `provider` list in `bindings.yaml`. Each entry
defines a connection, its permissions and the assets it publishes.
Service templates live under `services`, List refresh settings under
`lists` and subscriptions under `destinations`. Optional `freshness`
rules at the document root apply to every read of the named feature source.
The same document can come from an application database. A change of
endpoint or credentials requires a new runtime snapshot. The policy and
its logical replay inputs can stay unchanged.

A provider describes how to reach a backend. The resource or Action
reference identifies the operation. The runtime matches it against the
configured adapters and host grants before execution. For example, a
PostgreSQL connection may support Feature queries and State transactions
with independent authorization. HTTP uses the requested operation to shape
the payload. Message brokers share `type: mq` and select a driver. A file
driver interprets the bytes while its path chooses local or remote storage.
The [file connector](../packages/codel-connectors/src/files.rs) uses the
filesystem and HTTP client directly for local and HTTPS reads. It uses
OpenDAL for object stores, SFTP and HDFS. Compile these backends separately
to keep embedded builds small. The runtime owns deadlines, model snapshots
and List refresh. The host controls credentials and grants before any
remote operator is created. See [file locations](../packages/codel-runtime/README.md#file-locations).
This keeps location changes out of policy expressions and preserves
separate authorization for reads, writes and deliveries.

The [naming guide](guides/policy-authoring.md#naming-declarations-and-collections)
covers the same distinction for `operation`, `step`, `route` and Table `rows`.
For the binding format and authorization callback, see the
[runtime contract](../packages/codel-runtime/README.md#binding-contract).

Keep HTTP authentication headers, connection settings and file parsing
in those bindings. When moving a List between backends, preserve its
[matching rules](../spec/0.1/list.md#matching).

For a policy [migrating a text scanner](guides/policy-authoring.md#inspecting-text-with-a-service-and-a-model),
bind the scanner to an HTTP base URL with `service.invoke`. Remove the
former memory detector and `content.inspect` capability from that binding.

State lets a policy update a value that the next decision must observe.
A Feature can read the same value from a source, but it cannot conditionally
commit a change against the observed revision. Keep externally managed
lifecycles such as purchase settlement in the owning system. See
[choosing State](guides/policy-authoring.md#when-to-use-state) and the
[delegated purchase](domain-modeling.md#a-delegated-purchase).

The host can bind [State](../spec/0.1/state.md) to an embedded store or
remote provider. Configure the namespace and handle request IDs, duplicate
delivery and retries in the host. Keep retry keys outside the business
object. Reconcile an uncertain [commit](../spec/0.1/state.md#commit-and-retries)
before retrying a request.

### Feature queries and caching

The built-in runtime uses SQL for Feature aggregation, temporal queries
and [column-based lookups](../spec/0.1/feature.md#lookup). Redis supports
scalars and JSON objects with `GET` and hash members with `HGET`.
The [feature source format](../packages/codel-runtime/README.md#redis-lookup-keys)
determines how to read each record. The [lookup contract](../spec/0.1/contracts.md#feature)
tells an agent which fields it can select. HTTP providers cannot
publish feature sources. For an HTTP API, publish operations under `services` in the bindings and call
a [Service](../spec/0.1/service.md) directly from the Pipeline.
The host owns transport settings, response projection and read-only
permissions. Each step owns its arguments. A single operation can serve
several steps with different business responses to an outage.

Quote SQL table components separately, bind scalar
parameters and apply the host's row scopes. When a database computes an
aggregate, apply the same [evaluation cutoff](../spec/0.1/feature.md#evaluation-time)
as the policy.

The host sets cache lifetimes. Follow the [Lookup reuse rules](../spec/0.1/feature.md#lookup-results)
and separate entries by host access scope, provider binding and method.
For SQL, include the resolved table, selected field and all column names
with their typed values in ASCII column order. For Redis, include the
exact key, format and selected member for hash and JSON lookups. The catalog preserves
`lookup.keys` order because reordering a composite key changes the record
addressed. The [Redis prefix](../packages/codel-runtime/README.md#redis-lookup-keys)
remains private to the provider. Keep this cache separate
from the value a request has already observed.

### Resource design principles

Codel groups external resources by the operation a policy requests and
the guarantees it needs. One data store can support a List membership
test, a Feature lookup and a State update. Each operation has its own
rules for missing data, errors and writes.

The host manages connections and caches. The language defines what a
policy can observe, including [List refresh limits](../spec/0.1/list.md#refresh-rules),
[Service failures](../spec/0.1/service.md#failure-handling) and
[State commits and retries](../spec/0.1/state.md#commit-and-retries).

Before proposing a new resource kind, identify the evaluation rule or
consistency guarantee that the [existing kinds](guides/policy-authoring.md#choosing-a-resource)
cannot express. A new data source or protocol usually calls for a provider
binding. A new business task can often use existing kinds. For example,
a policy can [inspect text](../spec/0.1/service.md#text-inspection) through
a Service or request a prediction from a bound Model.

### Execution limits

The frontend enforces [source limits](../spec/0.1/expression.md#limits)
independently of parser stack layout and compiled representation.
The engine owns VM budgets, cache capacities and memory management.
Keep operational limits explicit in configuration and record them with
replay inputs. A host budget failure stops the request with
`E_EXECUTION_LIMIT`. Never reject a language-valid expression solely
because an optimization changed its compiled instruction count.

## Impact

For a new language construct, define its syntax, scope, evaluation order,
errors and acceptance cases in the [versioned specification](../spec/README.md).
Update the matching schema if the decoded shape changes. Keep the six
[schema files](../spec/0.1/schema/) together so relative references resolve.
Update the affected packages, examples and tests together.
Keep tests close to the code they exercise. For example, compiler tests
cover illegal score references, while engine tests cover score accumulation
and overflow.

## Verification

1. Build and test Codel independently. Run the [version-specific conformance
   suite](../spec/0.1/overall.md#evaluation-conformance) with controlled providers.
2. Run the same policy, input and provider responses through each available
   SDK language binding and the CLI. Compare decisions, errors, action
   intents and provider calls.
3. Each service can repeat the cases through its own API and verify that
   its integration preserves the same language behavior.

Check the compiler and engine against the same language version before
claiming support. The compiler must accept every valid policy and reject
invalid ones. The engine must implement all specified operations, including
external calls. Block the release if a valid policy compiles but cannot run
with valid bindings. Service integration tests are independent of this check.

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-18 | Describe direct Catalog calls, State identity and Action routing. |
| 2026-12-18 | Explain why policy-owned counters use State and ledger balances use Features. |
| 2026-12-18 | Separate Service contracts from Pipeline calls. |
| 2026-12-18 | Define Resource Bindings and explain how they map logical resources to providers. |
| 2026-12-18 | Define the Resource Catalog and its role in a deployment. |
| 2026-12-18 | Describe grouped Catalog v10 publication and effective permissions. |
| 2026-12-18 | Describe the Catalog v9 result shapes and Redis formats. |
| 2026-12-18 | Explain why composite Redis key order is part of the catalog. |
| 2026-12-18 | Describe Catalog version 8 and Redis result shapes. |
| 2026-12-18 | Describe on-demand updates to the CLI home catalog. |
| 2026-12-18 | Describe inline signatures and Catalog version 7. |
| 2026-12-18 | Show how a logical resource ID maps to a physical table. |
| 2026-12-18 | Defer SQL query connections until the first read. |
| 2026-12-18 | Describe the local CLI daemon, policy cache and reload behavior. |
| 2026-12-18 | Explain publication of authorized logical contracts. |
| 2026-12-17 | Document resource and column descriptions in the Feature catalog. |
| 2026-12-17 | Show how multiple Features share a catalog entry. |
| 2026-12-17 | Clarify which providers support Feature queries. |
| 2026-12-17 | Describe file and in-memory bindings, catalog visibility and snapshot publication. |
| 2026-12-17 | Explain when declarative policies help reviewers and agents, and when request facts suffice. |
| 2026-12-17 | Move remote file access into the Rust connectors and select OpenDAL backends at build time. |
| 2026-12-17 | Separate provider connections and file locations from resource operations. |
| 2026-12-17 | Explain the separation between Action references and host permissions. |
| 2026-12-17 | Define design criteria for built-in decision functions. |
| 2026-12-17 | Align the offline execution boundary with the final backtesting design. |
| 2026-12-17 | Document typed Actions and reliable dispatch. |
| 2026-12-16 | Link the proposed SDK and CLI design for offline backtesting. |
| 2026-12-16 | Document provider IDs, list declarations and host authorization. |
| 2026-12-16 | Collect provider setup, query caching and implementation conformance checks. |
| 2026-12-16 | Document how Codel classifies external resources and when to add a new kind. |
| 2026-12-16 | Align the provider overview with the six external resource kinds. |
| 2026-12-16 | Describe automatic reload, dependency tracking and monitoring across all SDKs. |
| 2026-12-16 | Document the shared SDK compilation cache, snapshot lifetime and explicit reload. |
| 2026-12-15 | Document HTTP model activation and batched inference. |
| 2026-12-15 | Describe the embedded runtime, scoped connectors and model execution. |
| 2026-12-15 | Align the language references with Codel 0.1. |
| 2026-12-14 | Add the shared ABI and language bindings. |
| 2026-12-14 | Document the standalone Rust implementation and SDK integration. |
| 2026-12-14 | Separate host binding configuration, execution budgets and replay diagnostics from language rules. |
| 2026-12-14 | Define Registry-based language selection and inheritance. |
| 2026-12-14 | Specify the SDK evaluation time, replay inputs and shared diagnostics. |
| 2026-12-14 | Map the compiler, engine, CLI and language SDKs to the shared package layout. |
