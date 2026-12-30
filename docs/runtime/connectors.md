# Runtime connectors

Start with the [binding contract](resources.md#binding-contract) and check provider capabilities before deployment.

[SQL](#sql-and-redis) · [Redis](#redis-lookup-keys) · [Files](#file-locations) · [HTTP](#http-data-requests) · [Model services](#http-model-service) · [Local models](#local-models)

## Build selection

Standard is the default for CLI installations and native SDK packages.
Full adds all 15 optional connectors. The Rust SDK
starts with the policy engine alone. Its `runtime` feature adds SQLite
(queries, State and local storage), HTTP/HTTPS resources and services,
HTTPS files, HTTP models and HTTP action delivery. Local files and in-memory
resources are always available with the runtime. These capabilities are
built into every CLI, including the base build.

From a checkout, choose one build per command. Custom packaging uses Python 3
at build time. Running Playground does not need a Python or Node.js installation.

```sh
./scripts/package.sh --list-connectors
./scripts/package.sh
./scripts/package.sh --connectors postgres,redis,kafka
./scripts/package.sh --connectors all
./scripts/package-bindings.sh --connectors mysql,file-s3
cargo build --release --locked -p codel-cli --features postgres,redis
```

| Capability | Optional names |
|---|---|
| SQL | `postgres`, `risingwave`, `mysql`, `clickhouse` |
| Key-value and graph | `redis`, `neo4j` |
| Delivery | `kafka`, `rabbitmq` |
| Remote files | `file-s3`, `file-gcs`, `file-oss`, `file-sftp`, `file-hdfs` |
| Local inference | `model-xgboost`, `model-lightgbm` |

Select both a model and its storage backend for remote artifacts.
[Local model workers](#local-models) need their own Python dependencies.
RisingWave shares a PostgreSQL transport, but each driver needs its own
selection. The same rule applies to ClickHouse and RabbitMQ over HTTP.
Build the intended Cargo package separately to avoid workspace feature unification.

Both scripts accept `none` (default), `all`, or a comma-separated list of
unique names. A custom build writes to `dist/custom/<selection>/` in canonical
order with a `connectors.json` manifest. Override the output root with
`CODEL_DIST`. Standard and Full CLI archives go to `dist/`. Full adds a
`-full` suffix. Both include `connectors.json`. Switch a standalone CLI
with `codel upgrade --full` or `codel upgrade --standard`. Normal upgrades
preserve the installed edition.
Use `codel upgrade --check` to check versions on a custom build and rebuild
with the same selection to update it.

Read `connectors.builtin`, `connectors.enabled` and `connectors.disabled` in
`codel capabilities` or the runtime SDK's `capabilities()`. They describe the
binary. Hosts must still authorize resources and delivery destinations.
A missing driver produces `E_BINDING` during activation of a required route,
a live schema check, a connector call or actual delivery. Binding decoding,
catalog projection, action simulation and recorded replay remain available.

A registry containing several pipelines can still load when only some of
them need an omitted driver. The general runtime validates the shared
contracts and rejects an unavailable driver when it is called. To check
a particular pipeline in advance use `policy.check_pipeline_runtime(&runtime, id)`.
Playground checks the selected pipeline before live evaluation. Its base
build runs the 80 local examples and replays all 118 recordings. For the
38 container cases, Playground offers an upgrade before a live run when a connector is missing.
Cancel to keep using recordings without Docker. A missing Kafka connector prevents broker delivery and leaves
decision evaluation and the projected delivery plan available.

## Check SQL schemas

Call `ResourceConfig::check_sql_schema` explicitly on **trusted, authorized**
resource configurations. It borrows the configuration, so the host can reuse it to create a
runtime. Neither startup nor catalog generation triggers a metadata check.

```rust
let config = codel::ResourceConfig::from_file(std::path::Path::new("resources.yaml"))?;
let one = config.check_sql_schema(Some("scenario_sqlite"))?;
let all = config.check_sql_schema(None)?;
```

Choose one call. A named provider must publish SQL feature sources or lists and
have a configured URL. Only that provider's connection settings are resolved.
The whole file still has to satisfy the static binding contract. With `None`,
every SQL query provider with feature sources or lists must pass. An unset URL
variable, blank value or malformed URL fails the check with `E_BINDING`.
SQL State stores manage their own storage and have no declared
feature source schema. Other adapters stay closed.

The check uses the provider's `timeout_ms` for its entire inspection. It
resolves physical table aliases and schemas as for execution, checks table
and column grants, and reads metadata for tables and views, including empty
ones. It checks declared columns, fixed scope, list fields, snapshot storage,
and configured freshness columns. Extra database columns are allowed. The
first error stops the check. Missing or incompatible columns produce
`E_BINDING`. Connection failures or timeouts can produce `E_PROVIDER`.
Diagnostics identify the provider without printing its URL.

| Logical type | Examples of compatible physical types |
|---|---|
| `STRING` | SQLite `TEXT`, PostgreSQL or MySQL `VARCHAR`, ClickHouse `String` |
| `INTEGER` | SQLite `INTEGER`, PostgreSQL or MySQL `BIGINT`, ClickHouse `Int64` |
| `NUMBER` | Integer types, floating-point types and supported decimal types |
| `BOOLEAN` | Native booleans, MySQL columns reported as `BOOLEAN`, SQLite integer flags |

RisingWave uses PostgreSQL wire types. ClickHouse `Nullable` and
`LowCardinality` wrappers preserve the underlying type. The check never
samples business rows. It cannot establish value ranges, SQLite storage
classes for individual values, JSON content, nullability or freshness.

The report contains two arrays. `checked` lists provider IDs and
`unverified` lists `provider.asset.field` paths for SQLite columns without
declared types and logical fields inside JSON snapshots. For snapshots the
dimension and payload columns must still exist. A successful call can return
empty `checked` or nonempty `unverified`. A deployment requiring full
coverage can enforce those conditions before it starts serving requests.

## SQL and Redis

Start from the [bindings fixture](../../tests/bindings/velocity.json).
For SQL set `driver` to `risingwave`, `postgres`, `sqlite`, `mysql` or
`clickhouse`. Set `url` to a reference such as `"${DATABASE_URL}"`.
ClickHouse uses its HTTP endpoint. Unqualified tables require `default_schema`
(`main` for SQLite), except that MySQL can select its database from the URL.
Without a default schema Codel emits an unqualified MySQL table name, keeping
the configured database name out of SQL traces.

SQL Feature and List providers require a `url` declaration. Activation
checks the configuration structure, reference syntax and policy mappings.
The first query to each provider resolves its URL and initializes its
connection pool or HTTP client. A branch that never reads the provider
needs no database credentials. A missing URL variable or invalid connection
setting fails that read with `E_BINDING`. A later read can retry a failed
initialization. Once initialized, concurrent queries share the same pool
or client until the runtime is replaced. Reload to change its URL.

To verify credentials and metadata before serving requests, explicitly
[check SQL schemas](#check-sql-schemas). This opens separate connections.
State storage, including the State adapter on a shared PostgreSQL provider,
has its own activation lifecycle.

Optional `scope` maps column names to constant values
added to every query. The SQL pool defaults to four connections. The source
timeout defaults to 3000 ms.

Declare a connection once. The compiled policy supplies the query plan.
An embedding host should authorize the physical tables and columns reported
by `sql_access` before preparing any connector. Standalone policies are
trusted. Publish a feature source once for all Features that read it.

~~~yaml
provider:
  - id: transactions_postgres
    type: sql
    driver: postgres
    url: '${TRANSACTIONS_URL}'
    default_schema: public
    feature_sources:
      transfer_history:
        table: transfers
        fields:
          uid: STRING
          occurred_at: INTEGER
          amount: INTEGER
          payee: STRING
          status: STRING
        timestamp: occurred_at
        aggregate:
          dimensions: [uid]
          methods: [COUNT, SUM, DISTINCT]
~~~

**SELECT** resolves the Feature’s `from` to a feature source. In the example
above, `from: transfer_history` reads `transfers` in the `public` schema.
The connector uses the source ID as the table or view name when `table`
is omitted. It derives key equalities from `lookup.where` and the value column
from the [resolved Lookup field](../../spec/0.1/feature.md#lookup-keys-and-fields).
The SQL connector accepts identifiers up to 63 bytes. It rejects a longer
column with `E_BINDING` before issuing a query. A longer Feature ID can
map to a shorter column through `lookup.field`. Declare non-text
ClickHouse keys in the feature source’s `fields` map.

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

### Event aggregation

Without a snapshot field, each event occupies one row. The source binding
selects the table and event timestamp. The Feature selects the dimension,
projection, window and filters.
Use a non-null integer Unix timestamp in UTC seconds and a complete event
source where an empty match proves zero events. SQL event aggregation
requires both event and publication columns to hold integer Unix seconds.
For an event source, the Catalog also publishes the mapped publication
column. A mapping without a separate field declaration implies INTEGER.
The connector rejects a declared text column during binding. SQLite checks stored values, including the
[reached filter operands](../../spec/0.1/feature.md#row-filters-and-templates). See the
[visibility and window rules](../../spec/0.1/feature.md#time-windows).

SQL sources with `append_only: true` or a mapped `available_at` require
raw event aggregation. Combining either setting with a snapshot field,
lookup or temporal mode fails at load time with `E_BINDING`. Use separate
sources for these operations. Raw event aggregation also rejects
`visible_at`, `watermark`, `source_revision`, `found`, `expires_at`,
`json: true` and nonzero `cache_ttl_seconds`. When an append-only binding
omits `available_at`, each aggregate must supply an INTEGER publication
column. See [Catalog migration](catalog.md#migrate-resource-configuration-and-snapshots).

If another equality supplies the SQL
access key, grant access to both columns. The first equality remains
a typed filter. Comparing integer columns to fractional thresholds
does not relax validation of the stored column.

Multiple Features can use this source within its declared modes. Here `transfer_history`
selects the `transfers` table. To change tables, set `table: settled_transfers`.
Declare the dimension, timestamp, projected and filtered fields in
`fields`. Supported types are `INTEGER`, `NUMBER`, `STRING` and `BOOLEAN`.

See [aggregate result types and empty inputs](../../spec/0.1/feature.md#aggregate-result-types).

Use `==` and `!=` on typed columns and ordering comparisons on numeric columns.
A literal null comparison compiles to `IS NULL` or `IS NOT NULL`. Use a flat
`all` for multiple predicates. The compiler prepares a logical plan from the
parsed expressions. During policy activation, the runtime validates the
binding and generates a parameterized SQL template for the target dialect.
Execution binds the scope, dimension, interval and filter operands in order.
The interval is `[as_of - window, as_of)`. Without a window the upper bound
still applies. For indexed reads, index scope, dimension, equality filters
and timestamp in that order.

The [precision and rounding rules](../../spec/0.1/feature.md#precision-and-rounding)
apply to every database. SQL computes counts, integer minima and maxima,
and distinct counts for INTEGER, STRING and BOOLEAN. For NUMBER, Codel
counts distinct binary64 values after conversion from database numbers. The query checks every selected value before
returning an extreme. For other numeric aggregates, SQL filters rows and
projects the input column with a validation flag. Streaming and scalar
queries share the [error priority](../../spec/0.1/feature.md#time-windows). Codel
computes the result with the same accumulator used for row snapshots.
This transfers more data than a scalar query. The SQLx drivers stream
rows. ClickHouse reads a bounded HTTP response. Median and percentile
retain the non-null samples for sorting. The tape stores the final tagged
result. Unsupported types, methods or filters fail with `E_BINDING`.

Historical reads require versioned snapshots or a complete immutable event log.
For the latter, set *append_only* and *available_at* on the entity. The named column must hold the actual publication
time as integer UTC seconds and must never be backdated. An event must occur
before the cutoff and be published at or before it. An unknown publication
time fails the query. If the Feature specifies an availability column it
must agree with the mapping. Deletions and in-place edits invalidate the
append-only guarantee. Freshness-protected resources still require snapshots.

~~~yaml
feature_sources:
  payment_events:
    table: events
    timestamp: event_timestamp
    aggregate: {dimensions: [uid], methods: [SUM]}
    available_at: received
    append_only: true
    fields: {uid: STRING, event_timestamp: INTEGER, received: INTEGER, amount: INTEGER}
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

### Expiring memberships

Use an SQL resource with a scalar value column and *expires_at* for one
entry per row. A null expiry has no upper bound. Historical rows must retain
all versions, with non-overlapping membership intervals for each value.
The reader uses inclusive publication and exclusive expiry and rejects
results above 10,000 entries. For live-only data omit `visible_at`.

~~~yaml
lists:
  watched_accounts:
    description: "Accounts under review"
    key: {type: STRING, description: "Account ID"}
    match_type: EXACT
    table: memberships
    field: account
    visible_at: valid_from
    expires_at: valid_until
~~~

Applications may register a separate Rust ManagedList per binding for
in-memory administration. Its add, remove and get_all operations keep
time-bounded membership. Persist administrative changes in the host.

### Published snapshots

For published snapshots, configure `visible_at` with the timestamp column.
The latest version at or before the cutoff must be unique. An optional
`found` column can prove an absent key. A present SQL NULL remains null.
A protected Feature also needs `watermark` and `source_revision` columns.
Times are integer Unix seconds. Require a matching revision,
`0 ≤ watermark ≤ visible_at ≤ as_of` and `as_of − watermark ≤ max_lag_seconds`.
A verified miss returns null. A missing historical row
alone cannot prove a miss. For example, a grouped view may omit users with
zero events. Publish a row with `found=false` and valid evidence for each
known absent user, or a row with a verified count of zero. Unknown history
stops the decision.

An entity without visibility or append-only metadata defaults to live-only reads. The requested cutoff must match the UTC
second at evaluation or batch start. Work crossing a second boundary keeps
that initial cutoff. A current source cannot reproduce a historical snapshot.
For unprotected SQL lookups the entity setting `cache_ttl_seconds` enables bounded reuse of found
values, including null. Historical cache entries include the evaluation cutoff.
No cache is enabled by default. Protected reads always recheck the source.

## Redis lookup keys

Set `type: kv`, `driver: redis` and a provider `key_prefix`
such as `balance:`. The prefix already ends in a colon. Resolve the
[lookup predicates](../../spec/0.1/feature.md#lookup-keys-and-fields) by
name, join values in `lookup.keys` order and prepend the prefix once.
The feature source ID contributes no text to the key.

| Prefix | Ordered keys | Facts | Redis key |
|---|---|---|---|
| `balance:` | `[account_id]` | `account_id = A1001` | `balance:A1001` |
| `balance:` | `[tenant_id, account_id]` | `account_id = A1001`, `tenant_id = shop42` | `balance:shop42:A1001` |

Use nonempty strings. Reserve `:` as the separator in a composite key.
A single key may contain `:`. Feature sources that share a prefix and the
same ordered values address the same Redis entry. Use distinct prefixes to
keep unrelated values separate on the same instance.

Put `lookup.keys` and the result declaration on each feature source.
Redis reads current data only. A lookup resolves its URL variable on
first use, so a policy that skips the lookup can run without Redis.
Activation still validates literal URLs and the key prefix. For example,
the [device score binding](../../examples/config/fraud/resources.yaml)
uses `device_risk:` to read the key `device_risk:DEV-3A65C8` for a flagged device.

| Feature source declaration | Command | Result |
|---|---|---|
| `value` | `GET key` | One scalar of the declared type |
| `format: hash` with `fields` | `HGET key field` | One hash member |
| `format: json` with `fields` | `GET key` | One top-level member of a JSON object stored as text |

For example, store `{"active":true}` under `account:A1001` and set the
provider prefix to `account:`.

~~~yaml
feature_sources:
  account_profiles:
    lookup: {keys: [account_id]}
    format: json
    fields:
      active: {type: BOOLEAN, description: "Whether the account is active"}
~~~

For scalar and hash reads, `STRING` preserves the stored text, including
leading zeros. Encode numbers and booleans as JSON literals such as
`600`, `12.5` or `true`. For JSON objects the selected member must already
have the declared type. See [lookup results](../../spec/0.1/feature.md#lookup-results)
for missing members, nulls and failures.

## File locations

The `file` driver describes the contents. Change only `path` to move a
single JSON List or a model between storage systems. The host must approve
the new location before loading it. `root` supports local directories only.

Full includes all five remote file backends. Standard reads local and HTTPS files.
The OpenDAL 0.60 backends require Rust 1.95 or later to build.
When embedding the Rust SDK or building the FFI directly, enable only the
backends needed. Each file feature on `codel` also enables `runtime`.
A disabled backend fails with `E_BINDING` during activation. To build a
smaller CLI, use `--features file-s3`, for example.

| Example `path` | Cargo feature | Host configuration |
|---|---|---|
| `watch.json`, `file:///srv/data/watch.json` | Base runtime | Relative paths start at the directory containing `resources.yaml`. Absolute paths also work. |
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

## HTTP data requests

For an ordinary HTTP endpoint the runtime POSTs JSON to `url`. Headers
`X-Corint-Resource`, `X-Corint-Asset`, `X-Corint-Operation` and `X-Corint-As-Of` carry the
policy ID, logical asset, operation and UTC Unix seconds. The body contains only the
resolved operation inputs. Configure the endpoint to accept these shapes.

| Operation | Request body | Successful response |
|---|---|---|
| `list` | `{"key":"acct-7"}` | Boolean or array of entries |
| `graph` | `{"start":1,"relation":"shared","target":"blocked","hops":2}` | `{"complete":true,"count":2}` |
| `model` | Model parameters as JSON posted to the configured model path. | Object matching the declared fields |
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

## Neo4j

Use a read-only database account. The Runtime opens the Bolt pool on the
first traversal. The logical `graphs` section is portable. Each entry has
one private `mappings` entry with the same key, as in the
[Fraud resources](../../examples/config/fraud/resources.yaml).

```yaml
provider:
  - id: network_neo4j
    type: graph
    driver: neo4j
    url: '${GRAPH_URL}'
    username: '${GRAPH_USER}'
    password: '${GRAPH_PASSWORD}'
    database: neo4j
    pool_size: 10
    timeout_ms: 3000
    mappings:
      links:
        start_label: Account
        start_field: id
        relationship: SHARES_DEVICE
        target_label: RestrictedAccount
        target_field: id
    graphs:
      links:
        description: Accounts linked through shared devices
        start: {type: STRING, description: Account ID}
        relation: shares_device
        target: restricted_account
        max_hops: 2
```

Use `bolt://host:7687` on loopback or `bolt+s://host:7687` with certificate
verification. Keep credentials out of the URL. Supply the database name
separately. Pool size defaults to 10 and the operation timeout to 3000 ms.
The earlier decision deadline still applies.

Index the start field and require unique, non-null start IDs. Use stable
target IDs. Mapping identifiers accept ASCII letters, digits and underscores,
starting with a letter or underscore. A traversal follows outgoing edges of
one type at depths 1 through the requested hop count (at most 64 and within
the published bound). It excludes the starting node, crosses intermediate
nodes regardless of label and counts distinct target IDs in one Cypher
query. The start ID is a bound string or integer parameter.

No matches produce a complete zero count. Set the optional provider
`max_count` to cap the number of distinct IDs. Exceeding the cap or finding
a target without its key returns `complete: false` and omits the count.
Connection, authentication and query failures follow the provider error path.

## Other resources

The following provider settings illustrate connector configuration only.
They publish no logical assets. To expose a resource, add its
[route and contract](resources.md#logical-contracts). A file List uses its binding’s
`reload_interval` in seconds. A failed refresh fails the read. Graph counts
distinct target nodes through the specified hop bound, excluding the start
even on cycles. Use [Neo4j](#neo4j) for direct Bolt access or `type: http` for a graph service. Use an HTTP REST
provider for [text inspection](../../spec/0.1/service.md#text-inspection).

```json
{
  "provider": [
    {"id":"blocklist_memory","type":"memory","entries":["acct-7"]},
    {"id":"watchlist_json","type":"file","driver":"json","path":"watch.json"},
    {"id":"account_links_memory","type":"memory","graph":{"relation":"shared","target":"blocked","edges":[[1,2],[2,3]],"targets":[3]}},
    {"id":"document_scanner_http","type":"http","url":"https://scanner.example.invalid"},
    {"id":"state_sqlite","type":"sql","driver":"sqlite","path":"state.sqlite"},
    {"id":"state_postgres","type":"sql","driver":"postgres","url":"${STATE_URL}","namespace":"payments"},
    {"id":"signals_http","type":"http","url":"https://signals.example.invalid","auth":{"type":"bearer","token":"${SIGNALS_TOKEN}"}},
    {"id":"remote_state_http","type":"http","url":"https://provider.example.invalid/call","status_url":"https://provider.example.invalid/status"}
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
A Service operation timeout yields [FAILED](../../spec/0.1/service.md#failure-handling). The overall request deadline aborts execution.
Keep the host journal for cross-process idempotency and reconciliation.

## Diagnostics and verification

The Rust Policy API exposes feature_catalog, feature_plan, prepare_features,
and feature_values. Prepare a standalone feature projection against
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

## HTTP prediction paths

For a REST predictor, set the provider base `url` and give each model
a `path` starting with `/`. The runtime appends it to the base path
and posts just the named inputs. Placeholders, absolute URLs, query strings,
fragments and parent segments are invalid. The caller sends no revision header.
For example, one HTTP provider can route different models to different endpoints.

```yaml
provider:
  - id: risk_http
    type: http
    url: https://scores.example.invalid/api
    models:
      payment_risk:
        path: /payments/v2/predict
        description: "Probability of payment fraud"
        inputs:
          amount: {type: INTEGER, description: "Amount in cents"}
        outputs:
          probability: {type: NUMBER, description: "Probability from zero to one"}
      refund_risk:
        path: /refunds/v1/predict
        description: "Probability of refund abuse"
        inputs:
          count: {type: INTEGER, description: "Prior refunds"}
        outputs:
          probability: {type: NUMBER, description: "Probability from zero to one"}
```

Changing only a path preserves the policy and catalog revisions. Keep the
deployment identity and artifact digest for audits. Use separate logical
IDs when a policy needs both predictions at once.

## HTTP model service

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
io = model["profile"]["io"]
contract = {
    "path": "/",
    "description": "Risk prediction",
    "inputs": {f["name"]: {"type": f["kind"].upper(), "description": f["name"]}
               for f in io["inputs"]},
    "outputs": {f["name"]: {"type": "NUMBER", "description": f["meaning"]}
                for f in io["outputs"]},
}
Path("resources.json").write_text(json.dumps({
    "provider": [{"id": "risk_http", "models": {"payment_risk": contract}, **binding}],
}))
```

For a policy that already uses other resources, merge this entry into its
`resources.yaml`. The corresponding Pipeline can use this step.

```yaml
- id: payment_risk
  model: payment_risk
  params: {age: "${facts.age}", amount: "${facts.amount}", count: "${facts.count}"}
  next: end
```

The dedicated protocol uses the provider's `model.identity` to verify
the published artifact. Its version belongs to the service protocol.
All aliases for that deployment share the same path prefix. Use `/` for
the service root. The client appends `/v1/describe` or the prediction
endpoint to the prefix. Match all input and output names. The
service accepts numeric, boolean and string inputs. Missing policy facts
still fail before prediction. Publish all outputs as `NUMBER` in the binding. The runtime
orders named values by the schema, checks output names and ranges, and
exposes `model.payment_risk.risk` in this example.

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

## Local models

Both local and remote files use the same model configuration. For example,
a host with read access to the `risk-models` bucket can load a single-output classifier.

```yaml
provider:
  - id: risk_xgboost
    type: file
    driver: xgboost
    models:
      payment_risk:
        path: s3://risk-models/risk.ubj
        input_order: [age, amount, count]
        description: "Local risk classifier"
        inputs:
          age: {type: INTEGER, description: "Age in years"}
          amount: {type: NUMBER, description: "Payment amount"}
          count: {type: INTEGER, description: "Number of prior payments"}
        outputs:
          probability: {type: NUMBER, description: "Risk probability"}
```

Use `type: file` and `driver: xgboost` or `driver: lightgbm`.
The provider can set `python` to an interpreter with NumPy and the
inference library. For each model set `path` to a file relative to the
resource file’s directory, an absolute path or a supported object URI. For
example, replace `s3://risk-models/risk.ubj` with `models/v2/risk.ubj`
to load the artifact from disk. Inference runs locally in both cases.

Each model gets its own worker. Declare numeric inputs and a single
`NUMBER` output. For multiple inputs, `input_order` must list each
input exactly once in the order used for training. One input needs no
explicit order. Set `sha256` on the model to pin the artifact. The runtime
checks the pin when present and records the actual digest in model evidence.
The worker checks the artifact digest, input width and output shape before
activation. The configured inputs must match all declared parameters. For a multi-output
model use the HTTP binding above. See [the executable model example](../../tests/runtime/models.py).

## Verification

Run `bash tests/bindings/run.sh` for the SQLite contract across four languages.
To repeat it on the disposable RisingWave fixture, set
`CODEL_TEST_RESOURCES=tests/bindings/velocity.json` and `VELOCITY_DB`.
The [State checks](../../tests/runtime/state.py) use temporary SQLite storage
and optional disposable databases from `TEST_POSTGRES` and `TEST_REDIS`.
With the native library built, set `PYTHONPATH=packages/codel-sdk-python`
and `CODEL_LIBRARY` to its absolute path. Run `python3 tests/runtime/databases.py`
with Docker for isolated MySQL 8.4 and ClickHouse 25.8 checks. The tests use
the embedded connectors directly and stop their containers after each run.

The [protocol test](../../tests/runtime/model_http.py) runs with the standard
bindings suite. Tests against a deployed model server belong to its host.

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-23 | Explain prefix isolation alongside the Redis key format. |
| 2026-12-19 | Separate backend behavior from the binding format. |
