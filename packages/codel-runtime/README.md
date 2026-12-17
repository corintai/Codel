# Codel Runtime

Use the standard Provider to run a policy directly from an application or the CLI.
The engine evaluates policy expressions, aggregation windows, control flow and
State writes. Runtime resolves the named resources, checks source evidence and
performs I/O. Hosts can opt into [Action delivery and recovery](../../docs/domains/actions/design.md)
with a separate local journal. Decision uses the same runtime and adds
authentication, publication and its own recovery mechanisms.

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
target/debug/codel execute --policy tests/bindings/runtime --as-of 120 \
  --bindings tests/bindings/velocity.json
target/debug/codel explain --policy tests/bindings/runtime --as-of 120 \
  --bindings tests/bindings/velocity.json --record /tmp/velocity-record.json
target/debug/codel replay --policy tests/bindings/runtime --record /tmp/velocity-record.json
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

## Named providers

Declare logical inputs and outputs in the policy. The host chooses a
connection for each logical asset and describes the wire format of each operation.

```yaml
feature:
  - id: risk_score
    from: profiles
    lookup:
      field: score
      by:
        uid: "${facts.uid}"

list:
  - {id: blocked, from: blocked}

service:
  - id: checks
    from: checks
    operation:
      - id: assess
        read_only: true
        response:
          fields: {score: NUMBER}
```

Configure connections and permissions once in a trusted `bindings.yaml`.

```yaml
provider:
  - id: history
    type: sql
    driver: postgres
    url: "${RISK_DB}"
    default_schema: risk
    pool_size: 8
    timeout_ms: 1000
    capabilities: [feature.lookup]
    datasets:
      profiles: {columns: {uid: text, score: number}}
    access:
      mode: read_only
      resources: [profiles]
      schemas: [risk]
      tables:
        profiles: {columns: [uid, score]}
      scope: {tenant: checkout}

  - id: local
    type: memory
    lists: [blocked]
    entries: [acct_7, acct_8]

  - id: risk_api
    type: http
    url: "${RISK_API}"
    auth: {type: bearer, token: "${RISK_TOKEN}"}
    limits: {max_concurrency: 16}
    access:
      methods: [GET]
      operations: [assess]
      paths: [/score]
    services:
      checks:
        assess:
          method: GET
          path: /score
          mapping: {score: risk.score}
```

Each published asset name selects one provider for reads. Several
Features can query `profiles` without changing this file. Omit `capabilities` to use all operations
implemented by its configured adapters. An explicit list is an allowlist.
An empty list grants nothing. Unknown or unsupported grants fail with
`E_BINDING`. The runtime checks each required capability before activation
and enforces the restrictions during dispatch, including direct SDK calls,
parallel reads, model batches and every member of a State commit.

`type` selects the connection family. Supply `driver` only for SQL, KV,
file and MQ. The referenced resource or Action selects the operation.
Bindings reject `protocol`, unknown drivers and unsupported combinations.

| Type | Driver | Capabilities and settings |
|---|---|---|
| `sql` | `postgres`, `mysql`, `sqlite`, `risingwave`, `clickhouse` | Query `url` for `feature.aggregate`, `feature.temporal`, `feature.lookup` or `list.contains`. See [SQL and Redis](#sql-and-redis) for driver restrictions. |
| `kv` | `redis` | `feature.lookup` via GET or HGET. Require `url` and `key_prefix`. |
| `sql`, `kv` | `sqlite`, `postgres`, `redis` | `state.read` and `state.write`. Use SQLite with `path`, or PostgreSQL or Redis with `url` and `namespace`. |
| `http` | Omit | Supply `url` for Service, [List, Graph, Model or State](#http-data-requests), or Action. Add `model` for the [model service](#http-model-service) with identity checks and batching. |
| `file` | `json` | `list.contains` from an array at `path` or a local `root` containing `<list-id>.json` for each List. |
| `file` | `lightgbm`, `xgboost` | `model.predict` with `path`, `inputs`, `output` and optional `python` and `sha256`. See [local models](#local-models). |
| `mq` | `kafka`, `rabbitmq` | `action.deliver` with a Kafka topic or a RabbitMQ exchange and routing key. See [delivery](../../docs/domains/actions/design.md). |
| `memory` | Omit | Supply `entries` for `list.contains`, `graph` for `graph.traverse`, or both. See [other resources](#other-resources). |

For combined reads and State on PostgreSQL or Redis, add
`state: {namespace: checkout}` to a query provider. The transactional
adapter uses the same URL, its own
connection management and the existing State namespace and receipt rules.
SQL table permissions and Redis key prefixes govern queries. Grant State
access separately through capabilities and asset names. Use a dedicated
provider when State needs different credentials.

### Access and lifecycle

- `access.resources` restricts logical asset names selected by `from`. A request writing State needs both read and
  write capabilities. `access.mode: read_only` disables State writes and
  permits only GET for REST Services. `read_write` adds no capabilities.
- SQL checks physical identifiers after resolving entity mappings.
  `access.schemas` restricts schemas. `access.tables` accepts a list of
  table names or a map of tables to column allowlists. An unqualified
  grant applies only in the configured default schema. Include keys,
  predicates and snapshot metadata. Fixed `scope` predicates are supplied
  by the host. Put `scope` or Redis `key_prefix` directly on the provider
  or under `access`, once only.
- REST `access.methods`, `operations` and `paths` are exact allowlists.
  These allowlists restrict the binding to Service calls.
  Paths are literal operation paths relative to the base URL. Use operation
  and method restrictions for parameterized paths. Service and data requests
  accept `auth: {type: bearer, token: "${TOKEN}"}`.
- `limits.max_concurrency` (1–4096) caps simultaneous calls per provider
  in a runtime snapshot. A model batch consumes one slot. A full provider
  returns `E_EXECUTION_LIMIT` immediately. Driver timeouts, connection
  pools, HTTP transport limits and decision deadlines still apply.
- Hosts can inspect `RuntimeConfig::capabilities(name)` and the original
  document before opening resources. In `Runtime::load_with`, call
  `config.restrict_capabilities(name, allowed)` to intersect the configured
  grants with a host allowlist. Use `register_with_capabilities` for
  custom SDK providers. The host decides which configurations
  to trust. A reload prepares a new registry and keeps old snapshots valid.

### Binding contract

Use the same object for a YAML file and a database JSON document.

| Key | Operator configuration |
|---|---|
| `provider` | List of connections with unique `id` and `type`. Omit when unused. |
| `freshness` | Optional publication requirements keyed by dataset name. All reads from that dataset must supply evidence. |

A provider publishes the assets it serves. Use a unique logical name across
all kinds. Consult the [language rules](../../spec/0.1/overall.md#external-capabilities)
for how policies select them. There is no implicit route by policy ID.

| Provider field | Example | Catalog type |
|---|---|---|
| `datasets` | `[events, customers]` or a map of SQL dataset settings | `feature` |
| `lists` | `[blocked]` or `{watch: {cache_ttl: 60}}` | `list` |
| `graphs` | `[account_links]` | `graph` |
| `models` | `[credit_risk]` | `model` |
| `services` | `{checks: {assess: {method: GET, path: /score}}}` | `service` |
| `stores` | `[counters]` | `state` |
| `destinations` | `[manual_review]` | `action` |

Only SQL and Redis query providers can publish `datasets`. An HTTP provider
with `datasets`, `feature.lookup`, `feature.aggregate` or `feature.temporal`
fails to load with `E_BINDING`. To migrate an existing Feature, move its
dataset to SQL and keep the same `from`. For a lookup, use `lookup.by` with
the SQL key columns, or keep `lookup.key` with Redis. To call an HTTP API
from a Pipeline, bind a Service operation under `services`.

Several output providers can subscribe to one destination. The dispatcher
visits them in provider declaration order. See [Action delivery](../../docs/domains/actions/design.md).
Service operations are nested directly under the asset name. Each
entry is keyed by the local operation ID. Set `method` to `GET`, `POST`,
`PUT`, `PATCH` or `DELETE` and specify a relative `path`. The runtime
encodes `{param}` path segments and the listed `query_params`. For POST,
PUT or PATCH, a `request_body` JSON template can insert typed values
such as `{"id":${customer}}`. Use a positive `timeout_ms` per operation
(default 10000). A policy requiring `read_only: true` must resolve to GET.

Optional `mapping` maps each logical output key to a path in the decoded
body, such as `risk.score` or `items[0].score`. When the policy declares
`response.fields`, a supplied mapping must cover exactly those names.
Without a mapping, use the response keys directly. Record logical parameters
and projected replies for replay. See the [payment fixtures](../../examples/test/fraud/payment/online/fixtures.json).

Only List routes accept `cache_ttl` and `reload_interval`, in seconds.
All writes in one State commit must resolve to the same store. The runtime
checks the complete batch before attempting any write.

## Resource catalog

`Bindings` is the public name for a decoded `RuntimeConfig`. Construct it from
a YAML or JSON file with `Bindings::from_file`, from bytes with `from_yaml`
or `from_json`, or from a database JSON object with `from_value`. Calling
`bindings.catalog()` projects logical metadata without resolving secrets,
opening connections or scanning databases. Apply any host restrictions first.
After activation, `runtime.catalog()` projects the authorized assets.
The snapshot contains `schema_version: 4`, a content hash in `revision` and
a sorted `catalog` array. Each item has a logical `id`, a `type` and effective
`capabilities`. Use `describe("profiles")` to retrieve one item by name.

Version 4 renames the catalog type `dataset` to `feature`. Each name under
`datasets` in the bindings identifies a source that one or more Features can
select with [`from`](../../spec/0.1/overall.md#external-capabilities).
The source ID and `feature.*` capabilities stay the same. Regenerate version
3 snapshots from the original bindings with `bindings.catalog()` or
[`codel catalog refresh`](../codel-cli/README.md#runtime-home-and-catalog).

Where configured, the projection includes public descriptions, allowed
dataset columns and types, Service operations and mapped result names,
graph relation and target, and model input and output names. A missing
signature means that metadata is unavailable. Avoid sensitive information
in descriptions. Provider IDs, SQL tables, secrets, transport addresses,
raw entries, graph data and physical subscribers stay private. One logical
destination appears once even when it has several subscribers.

`ResourceCatalog::from_json` checks the format and digest. The digest detects
changes to the projected contract. It cannot establish trust or freshness.
`Policy::check_catalog` checks required capabilities, asset IDs, operations,
declared delivery targets, graph relations and available model signatures.
Activation still checks connector-specific rules such as SQL mappings and
HTTP paths. Live authorization applies to every call and delivery.

| SDK | Supply an in-memory object | Read the active catalog |
|---|---|---|
| Rust | `Runtime::from_bindings(config, base)?` | `runtime.catalog()` |
| Python | `Policy(root, bindings=document)` or `Engine(root, bindings=document)` | `policy.catalog()` |
| TypeScript | `Policy.withBindings(root, document)` or `Engine.withBindings(root, document)` | `policy.catalog()` |
| Java | `Policy.withDocument(root, jsonObject)` or `Engine.withDocument(root, jsonObject)` | `policy.catalog()` |
| Go | `CompileWithDocument(root, doc)` or `OpenWithDocument(root, doc)` | `policy.Catalog()` |
| C ABI | Pass a JSON object as `bindings` to `compile` or `open` | Request `catalog` with the handle |

Use trusted documents. The C ABI resolves relative paths in a supplied
object from the working directory captured when the handle opens. Prefer
absolute paths for external assets. A live handle retains that object across
policy reloads. To change the document, prepare a new handle or use a
[Rust host loader](../codel-sdk-rust/README.md#database-backed-bindings).
Catalog access requires a managed runtime.

## Trusted bindings

Store `bindings.yaml` in a [runtime home](../codel-cli/README.md#runtime-home-and-catalog).
Use one mapping in Codel's restricted YAML syntax. Duplicate keys, aliases,
anchors and tags are rejected. An explicit `--bindings` path accepts YAML
or JSON. Keep production access decisions under
operator control. In configuration fields such as `url`, `status_url`, `token`
and `path`, use a literal or a quoted whole-field reference like `"${DEMO_URL}"`.
Use references for all secrets. Hosts authorize the original reference before
the runtime reads the environment. Names match `[A-Za-z_][A-Za-z0-9_]*`.
Embedded references, shell defaults and recursive expansion are unsupported.
Policy expressions such as `${facts.subject}` use a separate evaluator.
Missing or blank values fail binding unless explicitly optional. For example, to run with a local HTTP mock and an
isolated state file, supply the following binding and set both variables.

```yaml
provider:
  - id: checks
    type: http
    url: '${DEMO_CHECKS_URL}'
    services: {checks: {assess: {method: GET, path: /score}}}

  - id: quota
    type: sql
    driver: sqlite
    path: '${DEMO_QUOTA_FILE}'
    stores: [quotas]
```

Only execute repositories that you trust or have authorized.
Relative binding paths resolve from the containing directory.
Rust applications can inspect the compiled policy, typed configuration and
an indexed view before Codel opens resources. In this callback,
`document["providers"][id]` contains the provider settings with unresolved
environment references. The SDK also exposes compiled Service operations
under `service["operations"][id]` for host checks. An absent document
yields `None`. Validation errors abort activation. Use `config.source(name)` to inspect a query provider and `source.sql_access()`
for the tables and effective columns of SQL mappings and `source.scope`
for fixed predicates. The application defines its own access rules.

```rust
let repo = codel::Repository::load_with(root, |policy, config, document| {
    // Application callback checks only the requested resources and operations.
    permissions.validate(policy, config, document)?;
    let mut context = codel::RuntimeContext::default();
    context.headers.insert("x-application".into(), "checkout".into());
    context.state_namespace = "checkout/eu".into();
    Ok(context)
})?;
let result = repo.policy.execute(facts, now, &repo.runtime)?;
```

The host owns the headers sent to HTTP providers, services and remote models.
The state namespace separates keys and transaction receipts independently of
request headers. Neither field is accepted in a binding file. SQL `scope` adds
constant predicates to queries. Redis `key_prefix` prefixes all lookup keys.
Use 1–256 ASCII letters, digits, underscores or hyphens followed by a colon. The State prefix `codel:` is reserved.

### SQL and Redis

Start from the [bindings fixture](../../tests/bindings/velocity.json).
For SQL set `driver` to `risingwave`, `postgres`, `sqlite`, `mysql` or
`clickhouse`. Set `url` to a reference such as `"${DATABASE_URL}"`.
ClickHouse uses its HTTP endpoint. Unqualified tables require `default_schema`
(`main` for SQLite), except that MySQL can select its database from the URL.
Without a default schema Codel emits an unqualified MySQL table name, keeping
the configured database name out of SQL traces.

PostgreSQL, MySQL and RisingWave bindings may set `optional: true` when independent
examples share a policy set. Only an absent URL variable defers the connection.
The mapping is still validated. Reading an unconfigured source fails with
`E_PROVIDER`. Blank or malformed URLs still fail binding. By default all URL
variables are required. Reload the deployment after configuring the environment.

Optional `scope` maps column names to constant values
added to every query. The SQL pool defaults to four connections. The source
timeout defaults to 3000 ms.

Declare a connection once. The compiled policy supplies the query plan.
An embedding host should authorize the physical tables and columns reported
by `sql_access` before preparing any connector. Standalone policies are
trusted. Publish a dataset once for all Features that read it.

~~~yaml
provider:
  - id: transactions
    type: sql
    driver: postgres
    url: "${TRANSACTIONS_URL}"
    default_schema: public
    datasets: [transfers]
~~~

**SELECT** derives the table from the Feature’s `from`, keys from `lookup.by`
and the value column from `lookup.field` or the Feature ID. Bindings can
optionally override physical table names under `datasets`. Declare non-text
ClickHouse keys in the entity's `columns` map.

**Snapshots** use `field` to select a column holding a complete JSON row
array, shared by aggregation and elapsed-time Features. TEMPORAL defaults to
`records`. Each row must repeat the dimension with the same typed value.
An empty array represents a verified empty history.

**SQL Lists** use the List ID as the logical entity and `members` as the
default field. Override `table` or `field` for alternate physical storage.
Set `json: true` to decode a text field containing a JSON array. A positive
`cache_ttl` reuses the validated List for its cutoff and matching mode,
bounded by a positive `reload_interval`. Explicit zero disables caching.
See [snapshot tests](../../tests/runtime/snapshots.py).

#### Event aggregation

Without a snapshot field, each event occupies one row. Codel derives the
table, dimension, timestamp, projection, window and filters from the Feature.
Use a non-null integer Unix timestamp in UTC seconds and a complete event
source where an empty match proves zero events.

Multiple Features can aggregate `transfers` using just the connection above.
For a physical alias or explicit types, use this map instead of the list to the provider.

~~~yaml
datasets:
  transfers:
    table: settled_transfers
    columns: {amount: integer, payee: text, status: text}
~~~

The runtime infers types from the method and predicate literals without
querying database catalogs. The dimension, distinct projection and dynamic
equality operands default to text, numeric aggregates to integers and dynamic
ordering operands to numbers. If supplied, `columns` must include all projected
and filtered event fields. It can also override the dimension type. Supported
types are `integer`, `number`, `text` and `boolean`.

| Method | Supported input | Empty result |
|---|---|---|
| COUNT | All matching rows, including null fields | 0 |
| DISTINCT | Any declared column, ignoring nulls | 0 |
| MIN, MAX | Integer or number | null |
| SUM, AVG | Integer | null |
| STDDEV, MEDIAN, PERCENTILE | Integer or number on SQLite, PostgreSQL and RisingWave with the required SQL functions | null |

Use `==` and `!=` on typed columns and ordering comparisons on numeric columns.
A literal null comparison compiles to `IS NULL` or `IS NOT NULL`. Use a flat
`all` for multiple predicates. The compiler prepares a logical plan from the
parsed expressions. During policy activation, the runtime validates the
binding and generates a parameterized SQL template for the target dialect.
Execution binds the scope, dimension, interval and filter operands in order.
The interval is `[as_of - window, as_of)`. Without a window the upper bound
still applies. For indexed reads, index scope, dimension, equality filters
and timestamp in that order.

AVG retrieves the integer sum and non-null count and divides once in Codel.
Use columns whose sums fit the backend accumulator. Unsupported types, methods
or filters fail binding validation. Use row snapshots for other reductions,
including floating-point sums. SQL population standard deviation and
interpolated percentiles use database arithmetic. Use row snapshots when
exact agreement with the in-engine floating-point reduction is required.

Historical reads require versioned snapshots or a complete immutable event log.
For the latter, set *append_only* and *available_at* on the entity. The named column must hold the actual publication
time as integer UTC seconds and must never be backdated. An event must occur
before the cutoff and be published at or before it. An unknown publication
time fails the query. If the Feature specifies an availability column it
must agree with the mapping. Deletions and in-place edits invalidate the
append-only guarantee. Freshness-protected resources still require snapshots.

~~~yaml
datasets:
  events:
    available_at: received
    append_only: true
    columns: {amount: integer}
~~~
For replay, the engine records the tagged aggregate value.

Pass a fresh `QueryTrace` to `Runtime::evaluation_with_trace` to inspect SQL
templates, ordered parameters and database time in microseconds. The trace
retains up to 64 queries. Values are masked by default. For synthetic data only,
set `trace_parameters: true` on the provider to show parameters and aggregate
values. Strings over 512 bytes are omitted. Diagnostic traces are separate
from replay records.

Run `cargo test -p codel-runtime sqlite_prepared_aggregates` for SQLite and
`python3 tests/runtime/events.py` for the other four databases. The latter
uses disposable Docker containers and requires a local `psql` client.

#### Expiring memberships

Use an SQL resource with a scalar value column and *expires_at* for one
entry per row. A null expiry has no upper bound. Historical rows must retain
all versions, with non-overlapping membership intervals for each value.
The reader uses inclusive publication and exclusive expiry and rejects
results above 10,000 entries. For live-only data omit `visible_at`.

~~~yaml
lists:
  watch:
    table: memberships
    field: account
    visible_at: valid_from
    expires_at: valid_until
~~~

Applications may register a separate Rust ManagedList per binding for
in-memory administration. Its add, remove and get_all operations keep
time-bounded membership. Persist administrative changes in the host.

#### Published snapshots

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
stops the decision.

An entity without visibility or append-only metadata defaults to live-only reads. The requested cutoff must match the UTC
second at evaluation or batch start. Work crossing a second boundary keeps
that initial cutoff. A current source cannot reproduce a historical snapshot.
For Redis use this mode with GET or HGET, `driver: "redis"` and `key_prefix`. The default
result is a string. Set `json: true` for JSON-encoded numbers and objects.
For unprotected SQL lookups the entity setting `cache_ttl_seconds` enables bounded reuse of found
values, including null. Historical cache entries include the evaluation cutoff.
No cache is enabled by default. Protected reads always recheck the source.

### File locations

The `file` driver describes the contents. Change only `path` to move a
single JSON List or a model between storage systems. The host must approve
the new location before loading it. `root` supports local directories only.

The CLI, Decision and packaged native libraries enable `remote-files`.
The OpenDAL 0.60 backends require Rust 1.95 or later to build.
When embedding the Rust SDK or building the FFI directly, enable only the
backends needed. Each file feature on `codel` also enables `runtime`.
A disabled backend fails with `E_BINDING` during activation. To build a
smaller CLI, use `--no-default-features --features file-s3`, for example.

| Example `path` | Cargo feature | Host configuration |
|---|---|---|
| `watch.json`, `file:///srv/data/watch.json` | Base runtime | Relative paths start at the bindings directory. Absolute paths also work. |
| `https://storage.example/keys.json` | Base runtime | Direct HTTPS GET with status 200. Redirects are disabled. |
| `s3://bucket/risk.ubj` | `file-s3` | Set `AWS_REGION` or `AWS_DEFAULT_REGION`. Use the AWS credential chain and optionally `CODEL_FILE_S3_ENDPOINT` for a compatible store. |
| `gs://bucket/keys.json` | `file-gcs` | Use Google application credentials or `CODEL_FILE_GCS_TOKEN`. Optionally set `CODEL_FILE_GCS_ENDPOINT`. |
| `oss://bucket/keys.json` | `file-oss` | Set `CODEL_FILE_OSS_ENDPOINT` to the regional HTTPS endpoint. Use Alibaba Cloud credentials. Optional `CODEL_FILE_OSS_ADDRESSING_STYLE` accepts `virtual` (default), `path` or `cname`. |
| `sftp://archive/watch.json` | `file-sftp` | Set `CODEL_FILE_SFTP_ARCHIVE_ENDPOINT` to `reader@host:22` and `CODEL_FILE_SFTP_ARCHIVE_KEY` to a private key path. Pin the host key in the service account's `known_hosts`. Paths start at the SFTP login directory. |
| `hdfs://archive/data/watch.json` | `file-hdfs` | Set `CODEL_FILE_HDFS_ARCHIVE_ENDPOINT` to the NameNode URI, for example `hdfs://namenode:8020`. Optionally set `CODEL_FILE_HDFS_ARCHIVE_USER`. Paths start at the HDFS root. |

[Apache OpenDAL](https://docs.rs/opendal/0.60.0/opendal/services/) handles
the last five schemes in process. For SFTP and HDFS, the authority selects
an alias (ASCII letters, digits and underscores), uppercased in the
environment variable names. Deployments must provision endpoint settings
and read-only credentials directly in the host environment. Remove former
external storage helper configuration. Use HTTPS for object store endpoints.
Only loopback endpoints may use plain HTTP for tests. Keep credentials,
queries and fragments out of file URIs. Use literal object keys without
percent escapes or empty, `.` or `..` segments.

A model downloads once to a private temporary file retained for worker
restarts. Lists stream into memory and refresh according to `reload_interval`.
Each remote snapshot is limited to 256 MiB and 30 seconds. A shorter
decision deadline applies to a List refresh. The optional `sha256` pins a
single file to a lowercase hex digest. A failed refresh or digest mismatch
rejects the read. The [file tests](../../tests/runtime/files.py) cover
local paths and signed requests to loopback object stores. Run
`bash tests/bindings/run.sh` to build the FFI and run the suite.

### HTTP data requests

For an ordinary HTTP endpoint the runtime POSTs JSON to `url`. Headers
`X-Corint-Resource`, `X-Corint-Asset`, `X-Corint-Operation` and `X-Corint-As-Of` carry the
policy ID, logical asset, operation and UTC Unix seconds. The body contains only the
resolved operation inputs. Configure the endpoint to accept these shapes.

| Operation | Request body | Successful response |
|---|---|---|
| `list` | `{"key":"acct-7"}` | Boolean or array of entries |
| `graph` | `{"start":1,"relation":"shared","target":"blocked","hops":2}` | `{"complete":true,"count":2}` |
| `model` | Model parameters. `X-Model-Revision` carries the declared revision. | Object matching the declared fields |
| `state` | `{"state":"quota","key":"acct-7"}` | `found` with `value` and `revision` on a hit |
| `commit` | `{"writes":[...]}` with each State ID, `from`, key, baseline and value | `{"committed":true}` after atomic commit, HTTP 409 on conflict |

Commit uses `Idempotency-Key`. Recovery posts `{"transaction_id":"..."}` to
`status_url`. Service uses the method, path and body from its operation binding. Action
delivery uses its own host authorization and delivery payload. Use separate
IDs for distinct credentials. A plain URL with optional `timeout_ms` can
serve both evaluation and delivery. The runtime resolves environment
references for that URL on the first evaluation check or live delivery.
Restrict `capabilities` to the intended
operations and authorize each logical destination explicitly.

### Other resources

The following are independent binding examples. A file List uses its binding’s
`reload_interval` in seconds. A failed refresh fails the read. Graph counts
distinct target nodes through the specified hop bound, excluding the start
even on cycles. Use `type: http` for an external graph store. Use an HTTP REST
provider for [text inspection](../../spec/0.1/service.md#text-inspection).

```json
{
  "provider": [
    {"id":"blocked","type":"memory","entries":["acct-7"]},
    {"id":"watch","type":"file","driver":"json","path":"watch.json"},
    {"id":"network","type":"memory","graph":{"relation":"shared","target":"blocked","edges":[[1,2],[2,3]],"targets":[3]}},
    {"id":"document_scanner","type":"http","url":"https://scanner.example.invalid"},
    {"id":"local","type":"sql","driver":"sqlite","path":"state.sqlite"},
    {"id":"shared","type":"sql","driver":"postgres","url":"${STATE_URL}","namespace":"payments"},
    {"id":"signals","type":"http","url":"https://signals.example.invalid","auth":{"type":"bearer","token":"${SIGNALS_TOKEN}"}},
    {"id":"remote","type":"http","url":"https://provider.example.invalid/call","status_url":"https://provider.example.invalid/status"}
  ]
}
```

Use `type: kv`, `driver: redis` and a dedicated `namespace` for Redis State. SQLite creates `codel_state` and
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

### Diagnostics and verification

The Rust Policy API exposes feature_catalog, feature_plan, prepare_features,
feature_values and model_plan. Prepare a standalone feature projection against
the target runtime before calling feature_values. A request reuses each
observation. Runtime.cache_stats reports cross-request lookup hits and misses
per provider. Runtime.clear_cache invalidates stored SQL lists and lookup
results. Protected reads bypass cross-request lookup caching.

Use Policy.profile with a shared Metrics instance for operand traces, skip
reasons, durations and latency histograms. Protect the diagnostic output
as sensitive business data. Wall-clock samples stay outside the replay tape.

Policy.record_runtime captures binding, policy plan and observation digests
alongside freshness metadata. Retain the original record in a trusted journal.
These digests detect differences against that record but do not authenticate
the journal. Policy.reverify_models checks offline replay and evidence before
resubmitting frozen inputs only to the recorded HTTP models. Credentials and
endpoint routing remain deployment settings. Custom providers own the identity
and audit of their underlying physical connections.

### HTTP model service

Use `type: http` and a `model` object for the independent Decision
`model-service`. The client needs only the published **model** object with
`identity` and `profile`. Keep the artifact, publication credentials and
Python dependencies on the service.

An optional *activation_cases* array on an HTTP binding contains one to
sixteen model-level examples. Each includes all named inputs and expected
outputs. A mismatch blocks activation. Absolute and relative tolerances default
to zero. Each output must satisfy abs(actual − expected) ≤ atol + rtol × abs(expected).

~~~yaml
activation_cases:
  - inputs: {amount: 100, frequency: 3}
    expected: {risk: 0.42}
    atol: 0.000001
    rtol: 0
~~~

During deployment, save the approved version's
`GET /v1/models/{model_id}/versions/{revision}/test-config` response as
`test-config.json`. The following example extracts just the model metadata.
The host supplies any routing headers required by the service.

```python
import json
from pathlib import Path

model = json.loads(Path("test-config.json").read_text())["model"]
binding = dict(type="http", url="http://127.0.0.1:8380",
               model=model, timeout_ms=1000, concurrency=8)
Path("bindings.json").write_text(json.dumps({
    "provider": [{"id": "predictor", "models": ["risk"], **binding}]
}))
```

For a policy that already uses other resources, merge this entry into its
bindings. For example, the corresponding policy can declare this model.

```yaml
model:
  - id: risk
    from: risk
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
- Activation checks the schema and execution hashes, then calls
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

Both local and remote files use the same model configuration. For example,
a host with read access to the `risk-models` bucket can load a single-output classifier.

```yaml
provider:
  - id: predictor
    type: file
    driver: xgboost
    path: s3://risk-models/risk.ubj
    inputs: [age, amount, count]
    output: probability
```

For `type: file`, configure `driver` (`xgboost` or `lightgbm`), `path`,
ordered `inputs` and one numeric `output`. The optional
`python` path selects an interpreter with NumPy and the corresponding
inference library. Each model starts one private Python worker at load time.
The Model declaration supplies `revision`. One file binding serves a single
revision per runtime. The runtime computes the artifact SHA-256, compares
any configured pin and records the actual digest and revision in model
evidence. A computed digest alone cannot verify the publisher's identity.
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
bindings suite. Tests against a deployed model server belong to its host.
