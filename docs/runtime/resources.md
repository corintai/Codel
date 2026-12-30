# Resource configuration

The runtime decodes `resources.yaml` into a single `ResourceConfig`. Its
`catalog()` method exposes the logical contracts. `Runtime::from_resources`
activates a trusted configuration for execution.

Operators map assets to [connectors](connectors.md). Keep resource definitions and provider mappings together in `resources.yaml`.
Trusted authors can read that file. For a narrower view, share the
[public contracts](catalog.md) using an explicit export.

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

Configure connections and permissions in a trusted resource configuration file
(`resources.yaml`).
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

`type` selects the connection family. Supply `driver` only for SQL, KV, Graph,
file and MQ. The referenced resource or Action selects the operation.
Resource configurations reject `protocol`, unknown drivers and unsupported combinations.

| Type | Driver | Capabilities and settings |
|---|---|---|
| `sql` | `postgres`, `mysql`, `sqlite`, `risingwave`, `clickhouse` | Query `url` for `feature.aggregate`, `feature.temporal`, `feature.lookup` or `list.contains`. See [SQL and Redis](connectors.md#sql-and-redis) for driver restrictions. |
| `kv` | `redis` | `feature.lookup` via GET or HGET. Require `url` and `key_prefix`. |
| `sql`, `kv` | `sqlite`, `postgres`, `redis` | `state.read` and `state.write`. Use SQLite with `path`, or PostgreSQL or Redis with `url` and `namespace`. |
| `http` | Omit | Supply `url` for Service, [List, Graph, Model or State](connectors.md#http-data-requests), or Action. Add `model` for the [model service](connectors.md#http-model-service) with identity checks and batching. |
| `file` | `json` | `list.contains` from an array at `path` or a local `root` containing `<list-id>.json` for each List. |
| `file` | `lightgbm`, `xgboost` | `model.predict` under `models.<id>` with `path`, `input_order` (required when the model has multiple inputs) and optional `python` and `sha256`. Signatures (`inputs`, `outputs`) come from the resource contract. See [local models](connectors.md#local-models). |
| `mq` | `kafka`, `rabbitmq` | `action.deliver` with a Kafka topic or a RabbitMQ exchange and routing key. See [delivery](../domains/actions/design.md). |
| `graph` | `neo4j` | Use a [Bolt connection and physical mappings](connectors.md#neo4j) for `graph.traverse`. |
| `memory` | Omit | Supply `entries` for `list.contains`, `graph` for `graph.traverse`, or both. See [other resources](connectors.md#other-resources). |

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
- Hosts can inspect `ResourceConfig::capabilities(name)` and the original
  document before opening resources. In `Runtime::load_with`, call
  `config.restrict_capabilities(name, allowed)` to intersect the configured
  grants with a host allowlist. Use `register_with_capabilities` for
  custom SDK providers. The host decides which configurations
  to trust. A reload prepares a new registry and keeps old snapshots valid.

### Binding contract

Each binding maps a logical resource to a provider. Use the same object
for a YAML file and a database JSON document.

| Key | Operator configuration |
|---|---|
| `provider` | List of connections with unique `id` and `type`. Omit when unused. |
| `destinations` | Optional map of Action destinations. Each entry declares `description`, `params` and an ordered `providers` list. |
| `freshness` | Optional publication requirements keyed by feature source name. All reads from that feature source must supply evidence. |

A provider publishes the assets it serves. Use a unique logical name across
all kinds. Consult the [language rules](../../spec/0.1/overall.md#external-capabilities)
for how policies select them. There is no implicit route by policy ID.

| Binding and Resource Catalog group | Inline contract | Policy reference |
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

For SQL, `feature_sources.<id>.table` names the database table or view.
If omitted, the connector uses the feature source ID. The
[examples](../examples.md) always spell out the mapping, even when the
names match. Redis lookups use keys and do not need a SQL table.

Each destination selects its output providers. The dispatcher visits them
in the order set by `destinations.<id>.providers`. See [Action delivery](../domains/actions/design.md).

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
[resources.yaml](../../packages/codel-runtime/schema/resources.json). The group determines the resource type.
Declare the [logical signature](../../spec/0.1/contracts.md) alongside its physical
settings. The runtime validates all signatures and routes before activation,
including unused assets. It rejects the old top-level `contracts` key, lists
of IDs and explicit resource `type` fields with `E_BINDING`.

Declare each Action destination once in the top-level `destinations` map.
Specify `description`, `params` and an ordered, nonempty `providers` list.
Each ID must identify a distinct delivery-capable provider. The runtime rejects
`destinations` inside provider entries. To migrate, collect the IDs of providers
that used the same destination and list them in their original delivery order.
See [the two-provider example](../domains/actions/design.md).
A contract cannot create a route, add a capability
or override a grant. The resource schema covers the document envelope and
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
    providers: [transfer_review_http]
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
[Risk](../../examples/config/risk/resources.yaml),
[Fraud](../../examples/config/fraud/resources.yaml),
[Security](../../examples/config/security/resources.yaml) and
[Agent governance](../../examples/config/agent-governance/resources.yaml)
configurations for complete examples.

## Trusted resource configuration

Store `resources.yaml` in a [runtime home](../cli/README.md#runtime-home-and-resource-catalog).
Use one mapping in Codel's restricted YAML syntax. Duplicate keys, aliases,
anchors and tags are rejected. An explicit `--resources` path accepts YAML
or JSON. Keep production access decisions under
operator control. In configuration fields such as `url`, `status_url`, `token`
and `path`, use a literal or a quoted whole-field reference like `"${DEMO_URL}"`.
Use references for all secrets. Hosts authorize the original reference before
the runtime reads the environment. Names match `[A-Za-z_][A-Za-z0-9_]*`.
Embedded references, shell defaults and recursive expansion are unsupported.
Policy expressions such as `${facts.subject}` use a separate evaluator.
A missing or blank environment value fails when the adapter resolves it.
[SQL queries and Redis lookups](connectors.md#sql-and-redis) resolve URL variables on first use. To run with a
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
environment references. Read `document["destinations"][id]["providers"]`
for the ordered delivery targets. This list grants no permissions.
The SDK also exposes compiled Service operations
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
request headers. Neither field is accepted in a resource file. SQL `scope` adds
constant predicates to queries. Redis `key_prefix` prefixes all lookup keys.
Use 1–256 ASCII letters, digits, underscores or hyphens followed by a colon. The State prefix `codel:` is reserved.

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-19 | Group provider contracts and host controls. |
