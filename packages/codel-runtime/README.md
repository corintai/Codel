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
    from: customer_risk_scores
    lookup:
      field: score
      where: uid == facts.uid

pipeline:
  id: screen
  step:
    - {id: risk, service: risk_checks.assess, next: end}
  decision:
    - when: service.risk.score == null
      results: {outcome: REVIEW}
    - when: service.risk.score < 0.5
      results: {outcome: APPROVE}
    - default: true
      results: {outcome: REVIEW}
```

Configure connections and permissions in a trusted Resource Bindings file
(`bindings.yaml`).
The examples give each provider a driver or type suffix. For instance,
`history_postgres` publishes `customer_risk_scores` from the `profiles`
table. Only the business ID appears in the policy.

```yaml
provider:
  - id: history_postgres
    type: sql
    driver: postgres
    url: '${RISK_DB}'
    default_schema: risk
    pool_size: 8
    feature_sources:
      customer_risk_scores:
        table: profiles
        description: "One current risk score per customer."
        fields:
          uid: {type: STRING, description: "Customer identifier"}
          score: {type: NUMBER, description: "Probability of default from 0 to 1"}
        lookup:
          keys: [uid]
    access:
      mode: read_only
      resources: [customer_risk_scores]
      schemas: [risk]
      tables:
        profiles:
          columns: [uid, score]
      scope:
        tenant: checkout

  - id: blocklist_memory
    type: memory
    lists:
      blocked_accounts:
        description: "Blocked accounts"
        key: {type: STRING, description: "Account ID"}
        match_type: EXACT
    entries: [acct_7, acct_8]

  - id: risk_http
    type: http
    url: '${RISK_API}'
    auth:
      type: bearer
      token: '${RISK_TOKEN}'
    limits:
      max_concurrency: 16
    access:
      methods: [GET]
      operations: [assess]
      paths: [/score]
    services:
      risk_checks:
        description: "Risk checks"
        operations:
          assess:
            method: GET
            path: /score
            mapping:
              score: risk.score
            description: "Retrieve the current score"
            params: {}
            response:
              score: {type: NUMBER, description: "Risk score"}
```

Each published asset name selects one provider for reads. Several
Features can query `customer_risk_scores` without changing this file.
Omit provider-level `capabilities` to use all operations implemented by
the configured adapters. An explicit list is an allowlist.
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

Resource Bindings map logical resources to providers. Use the same object
for a YAML file and a database JSON document.

| Key | Operator configuration |
|---|---|
| `provider` | List of connections with unique `id` and `type`. Omit when unused. |
| `freshness` | Optional publication requirements keyed by feature source name. All reads from that feature source must supply evidence. |

A provider publishes the assets it serves. Use a unique logical name across
all kinds. Consult the [language rules](../../spec/0.1/overall.md#external-capabilities)
for how policies select them. There is no implicit route by policy ID.

| Provider and Resource Catalog group | Inline contract | Policy reference |
|---|---|---|
| `feature_sources` | `lookup`, `aggregate` or `temporal` alongside `fields` or `value` | `feature` |
| `lists` | `key` and `match_type` | `list.<asset>` |
| `graphs` | `start`, `relation`, `target` and `max_hops` | `graph: <asset>` |
| `models` | `inputs` and `outputs` alongside the private `path` | `model: <asset>` |
| `services` | `operations` with typed parameters and responses | `service` |
| `state_stores` | `key_types` and `value_types` | `state` |
| `destinations` | `params` shared by all subscribers | `to: <destination>` |

Only SQL and Redis query providers can publish `feature_sources`. An HTTP provider
with `feature_sources`, `feature.lookup`, `feature.aggregate` or `feature.temporal`
fails to load with `E_BINDING`. To migrate an existing Feature, move its
feature source to SQL and keep the same `from`. For SQL or Redis lookups, match
the keys in `lookup.keys` using `lookup.where`. To call an HTTP API
from a Pipeline, bind a Service operation under `services`.

Several output providers can subscribe to one destination. The dispatcher
visits them in provider declaration order. See [Action delivery](../../docs/domains/actions/design.md).

A host can evaluate intents with an empty `RuntimeContext.action_grants`.
During activation the runtime checks parameters against bound destination
signatures. The effective Catalog omits destinations without delivery grants.
Dispatch still requires authorization for every subscriber.
Declare Service operations under `services.<id>.operations`. Each
entry is keyed by the local operation ID. Set `method` to `GET`, `POST`,
`PUT`, `PATCH` or `DELETE` and specify a relative `path`. The runtime
encodes `{param}` path segments and the listed `query_params`. For POST,
PUT or PATCH, a `request_body` JSON template can insert typed values
such as `{"id":${customer}}`. Use a positive `timeout_ms` per operation
(default 10000). Parallel calls must resolve to GET. The Catalog publishes the derived read-only flag.

Optional `mapping` maps each logical output key to a path in the decoded
body, such as `risk.score` or `items[0].score`. A mapping must cover the operation’s declared `response` fields.
A successful response must contain every declared field with the correct type.
Without a mapping, use the response keys directly. Record logical parameters
and projected replies for replay. See the [payment fixtures](../../examples/test/fraud/payment/online/fixtures.json).

Only List routes accept `cache_ttl` and `reload_interval`, in seconds.
All writes in one State commit must resolve to the same store. The runtime
checks the complete batch before attempting any write.

## Logical contracts

Use a map keyed by logical ID for each resource group in
[bindings.yaml](schema/bindings.json). The group determines the resource type.
Declare the [logical signature](../../spec/0.1/contracts.md) alongside its physical
settings. The runtime validates all signatures and routes before activation,
including unused assets. It rejects the old top-level `contracts` key, lists
of IDs and explicit resource `type` fields with `E_BINDING`.

For each Action destination, put `description` and `params` on exactly one
subscriber. Other subscribers use the same key with `{}`. Any provider
may supply the signature. Missing or duplicate definitions fail even if
the duplicate signatures match. See [the two-subscriber example](../../docs/domains/actions/design.md).
A contract cannot create a route, add a capability
or override a grant. The bindings schema covers the document envelope and
logical contracts. The runtime checks driver settings and cross-references.

```yaml
provider:
  - id: scenario_sqlite
    type: sql
    driver: sqlite
    url: '${PROFILE_DB}'
    default_schema: main
    feature_sources:
      borrower_profiles:
        table: profiles
        description: "Current credit profile per borrower"
        fields:
          subject: {type: STRING, description: "Borrower identifier"}
          credit_points: {type: INTEGER, description: "Credit score in points", nullable: false}
        lookup:
          keys: [subject]

  - id: transfer_review_http
    type: http
    url: '${REVIEW_URL}'
    path: /review
    fields: [operation]
    destinations:
      open_manual_review:
        description: "Queue a transfer for human review"
        params:
          operation: {type: STRING, description: "Transfer identifier"}
          probability: {type: NUMBER, description: "Estimated risk", required: false}
```

Use [the matching rules](../../spec/0.1/contracts.md) to check a policy.
Use the following fields to document the deployment.

| Group | Binding and published metadata |
|---|---|
| `feature_sources` | Keep typed `fields` alongside the query modes. Optional `nullable` describes stored values. Omit it when unknown. Declare one or more modes. SQL `lookup.keys` lists the key columns. Redis declares ordered `lookup.keys` and either a scalar `value` or a `format` with typed `fields`. Both `aggregate` and `temporal` declare `dimensions`. Set `timestamp` once beside these modes, including for unwindowed aggregates. Declare `methods` under `aggregate`. |
| `lists` | Give the key a type and a description. Choose one `match_type` from `EXACT`, `PREFIX` and `REGEX`. List entries stay private. |
| `services` | Describe every operation under `operations`. Each has `description`, `params` and `response`. Declare every path, body and query parameter. Path and body placeholders are mandatory. Query parameters may be optional. Projected response names must agree with the mapping. The runtime derives `read_only` from GET. |
| `models` | Declare a private `path`, typed `inputs` and typed `outputs`. Match an adapter signature when supplied. |
| `graphs` | Describe the typed `start` key and supply `relation`, `target` and `max_hops`. Match the relation and target of an in-memory graph. |
| `state_stores` | List the store's `key_types` and `value_types`. The effective capabilities determine whether writes are allowed. |
| `destinations` | Declare one `params` map per destination. Every field selected by any subscriber must be required. Each subscriber still projects its own payload. |

Every non-Feature contract includes a public `description`. Typed fields use
`type` and `description`. Service and Action parameters default to required.
Use `required: false` for an optional parameter. Service inputs can also
use `ARRAY` and `OBJECT`. Those types check the container only. See the
[Risk](../../examples/config/risk/bindings.yaml),
[Fraud](../../examples/config/fraud/bindings.yaml),
[Security](../../examples/config/security/bindings.yaml) and
[Agent governance](../../examples/config/agent-governance/bindings.yaml)
configurations for complete examples.

## Resource Catalog

The Rust type `Bindings` represents Resource Bindings and is an alias for
`RuntimeConfig`. Construct it from
a YAML or JSON file with `Bindings::from_file`, from bytes with `from_yaml`
or `from_json`, or from a database JSON object with `from_value`. Calling
`bindings.catalog()` projects logical metadata without resolving secrets,
opening connections or scanning databases. Apply any host restrictions first.
After activation, `runtime.catalog()` projects the authorized assets.
The [v12 snapshot](schema/catalog.json) contains `schema_version: 12`,
a content hash in `revision` and one map per nonempty resource group.
A resource's group and map key identify it. Read the authorized signature
directly from the entry. For example, `describe("borrower_profiles")`
returns the body of `feature_sources.borrower_profiles`, including
`lookup.keys` and `fields`. Search also matches group names and permitted
capability names such as `feature.lookup`.

A Service operation contains `params`, `response` and the derived
`read_only` flag. Only State stores publish explicit `capabilities`,
either `[read]` or `[read, write]`. Provider-level capability allowlists
still restrict what the host may expose. See the
[matching rules](../../spec/0.1/contracts.md) for each resource kind.

For v12 move `aggregate.timestamp` and `temporal.timestamp` to one
`feature_sources.<name>.timestamp` in Bindings. Choose the column that
represents [event time](../../spec/0.1/feature.md#event-time) for the source.
Remove time selectors from policies and regenerate the Catalog. Keep
`available_at` for publication visibility. A missing event time binding
fails with `E_BINDING`, even if a column is named `event_timestamp`.

For v11 replace the old list of supported modes with one `match_type` per
logical List. Publish two names if consumers need distinct modes.
A State store with one value type allows the policy to omit `value_type`.
Model inputs and outputs, Graph relation and target, and delivery parameters
belong to the corresponding Catalog entries. Use `Policy::with_catalog`
to run an offline fixture with resolved List modes and output types.

Rename the old provider keys `datasets` and `stores` to `feature_sources`
and `state_stores`. Rebuild exported snapshots from the migrated bindings.
Older snapshots and bindings are rejected.
See [describing Feature sources](../../docs/architecture.md#describing-feature-sources)
for the binding formats and visibility rules.

Avoid sensitive information
in descriptions. Provider IDs, SQL tables, secrets, transport addresses,
raw entries, graph data and physical subscribers stay private. One logical
destination appears once even when it has several subscribers.

`ResourceCatalog::from_json` checks the format and digest. The digest detects
changes to the projected contract. It cannot establish trust or freshness.
`Policy::check_catalog` checks all referenced assets against their signatures.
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
Resource Catalog access requires a managed runtime.

## Trusted bindings

Store `bindings.yaml` in a [runtime home](../codel-cli/README.md#runtime-home-and-resource-catalog).
Use one mapping in Codel's restricted YAML syntax. Duplicate keys, aliases,
anchors and tags are rejected. An explicit `--bindings` path accepts YAML
or JSON. Keep production access decisions under
operator control. In configuration fields such as `url`, `status_url`, `token`
and `path`, use a literal or a quoted whole-field reference like `"${DEMO_URL}"`.
Use references for all secrets. Hosts authorize the original reference before
the runtime reads the environment. Names match `[A-Za-z_][A-Za-z0-9_]*`.
Embedded references, shell defaults and recursive expansion are unsupported.
Policy expressions such as `${facts.subject}` use a separate evaluator.
A missing or blank environment value fails when the adapter resolves it.
[SQL queries](#sql-and-redis) resolve their URL on first use. To run with a
local HTTP mock and an isolated State file, supply the following binding
and set both variables.

```yaml
provider:
  - id: risk_http
    type: http
    url: '${DEMO_CHECKS_URL}'
    services:
      risk_checks:
        description: "Risk checks"
        operations:
          assess:
            method: GET
            path: /score
            description: "Fetch a risk score"
            params: {}
            response:
              score: {type: NUMBER, description: "Risk score"}

  - id: quota_sqlite
    type: sql
    driver: sqlite
    path: '${DEMO_QUOTA_FILE}'
    state_stores:
      usage_quotas:
        description: "Quota by account"
        key_types: [STRING]
        value_types: [INTEGER]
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

### Check SQL schemas

Call `Bindings::check_sql_schema` explicitly on **trusted, authorized**
bindings. It borrows the configuration, so the host can reuse it to create a
runtime. Neither startup nor catalog generation triggers a metadata check.

```rust
let bindings = codel::Bindings::from_file(std::path::Path::new("bindings.yaml"))?;
let one = bindings.check_sql_schema(Some("scenario_sqlite"))?;
let all = bindings.check_sql_schema(None)?;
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

### SQL and Redis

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

**SELECT** derives the table from the Feature’s `from`, key equalities from `lookup.where`
and the value column from `lookup.field` or the Feature ID. Bindings can
optionally override physical table names under `feature_sources`. Declare non-text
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

#### Event aggregation

Without a snapshot field, each event occupies one row. The source binding
selects the table and event timestamp. The Feature selects the dimension,
projection, window and filters.
Use a non-null integer Unix timestamp in UTC seconds and a complete event
source where an empty match proves zero events.

Multiple Features can use this source within its declared modes. Here `transfer_history`
selects the `transfers` table. To change tables, set `table: settled_transfers`.
Declare the dimension, timestamp, projected and filtered fields in
`fields`. Supported types are `INTEGER`, `NUMBER`, `STRING` and `BOOLEAN`.

| Method | Supported input | Empty result |
|---|---|---|
| COUNT | All matching rows, including null fields | 0 |
| DISTINCT | Any declared column, ignoring nulls | 0 |
| MIN, MAX, SUM | Integer or number, preserving the input type | null |
| AVG, STDDEV, MEDIAN, PERCENTILE | Integer or number, returning NUMBER | null |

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
apply to every database. SQL computes counts, exact distinct counts and
integer minima and maxima. For other numeric aggregates, SQL filters rows
and projects the input column and any required publication time. Codel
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

#### Expiring memberships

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

#### Published snapshots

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

### Redis lookup keys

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
A single key may contain `:`. The [example](../../docs/examples.md#redis-composite-lookup)
uses three prefixes on one Redis instance. Feature sources that share a prefix and
the same ordered values address the same Redis entry.

Put `lookup.keys` and the result declaration on each feature source.
Redis reads current data only.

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

### Other resources

The following provider settings illustrate connector configuration only.
They publish no logical assets. To expose a resource, add its
[route and contract](#logical-contracts). A file List uses its binding’s
`reload_interval` in seconds. A failed refresh fails the read. Graph counts
distinct target nodes through the specified hop bound, excluding the start
even on cycles. Use `type: http` for an external graph store. Use an HTTP REST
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

### Diagnostics and verification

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

### HTTP prediction paths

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
io = model["profile"]["io"]
contract = {
    "path": "/",
    "description": "Risk prediction",
    "inputs": {f["name"]: {"type": f["kind"].upper(), "description": f["name"]}
               for f in io["inputs"]},
    "outputs": {f["name"]: {"type": "NUMBER", "description": f["meaning"]}
                for f in io["outputs"]},
}
Path("bindings.json").write_text(json.dumps({
    "provider": [{"id": "risk_http", "models": {"payment_risk": contract}, **binding}],
}))
```

For a policy that already uses other resources, merge this entry into its
bindings. The corresponding Pipeline can use this step.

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

### Local models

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
bindings directory, an absolute path or a supported object URI. For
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
`CODEL_TEST_BINDINGS=tests/bindings/velocity.json` and `VELOCITY_DB`.
The [State checks](../../tests/runtime/state.py) use temporary SQLite storage
and optional disposable databases from `TEST_POSTGRES` and `TEST_REDIS`.
With the native library built, set `PYTHONPATH=packages/codel-sdk-python`
and `CODEL_LIBRARY` to its absolute path. Run `python3 tests/runtime/databases.py`
with Docker for isolated MySQL 8.4 and ClickHouse 25.8 checks. The tests use
the embedded connectors directly and stop their containers after each run.

The [protocol test](../../tests/runtime/model_http.py) runs with the standard
bindings suite. Tests against a deployed model server belong to its host.
