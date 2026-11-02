# Feature

A Feature is a named value obtained by aggregation, state calculation, an expression,
or a lookup. Definitions are separate from the Rules and Pipelines that consume them.
`datasource` references a host binding; it does not declare a connection or credentials.

This page defines the online Feature extension. Strict [Core](overall.md) rejects
dynamic `features.*` access. To use a computed Feature in Core, the host supplies its value
as an ordinary declared event input before execution; reading that input performs no query.

The [revised Lookup definition](#lookup) uses `feature_key` and an explicit nested
`lookup` query. It is implemented for
PostgreSQL/SQLite/RisingWave `select` and Redis `get`/`hget`. Legacy sections describe
the old syntax retained for migration. External queries remain an online extension;
strict Core and its fixed-cutoff FeaturePlan do not gain Lookup admission.

## Documents and common fields

A Feature document contains a `features` sequence, an optional collection `version`
(default `"0.2"`), and optional `metadata` containing string values. The collection
version is a format label; it does not select Core admission or translate older syntax.
Each item defines one Feature. A bare item needs the `features:` wrapper.
`feature_key` selects the explicit identity format: it is the reference key, `name`
is optional display metadata, and `id` is an optional opaque system identifier.
In legacy documents without `feature_key`, `name` remains the reference key.
The collection version label does not switch these meanings; field presence does.
Rules are separate documents and are not registered by loading a Feature collection.

| Field | Requirement and meaning |
| --- | --- |
| `feature_key` | Required in the new format: a nonempty identifier used for registration, dependencies and `features.<feature_key>` references. |
| `name` | Optional display name when `feature_key` is present; otherwise the required legacy reference key. |
| `id` | Optional system-generated identifier in the new format; not a query or dependency key. |
| `type` | Required: `aggregation`, `state`, `expression` or `lookup` for the methods defined here. |
| `description` | Optional description; defaults to an empty string. |
| `dependencies` | Optional list of Feature names; expression dependencies are inferred and merged with this list. `depends_on` is not this field's name. |
| `enabled` | Optional boolean, default `true`. A disabled Feature returns null without computing its dependencies. |
| `tags` | Optional string list for organization. |
| `version` | Optional Feature revision label, default `"1.0"`; distinct from the collection format label. |

Reference keys must be unique within a collection; display names need not be unique. Missing dependencies fail execution;
cycles are rejected. Batch registration and directory loading require a complete
dependency graph. Shared dependencies are computed once per execution request.
Registration of one definition may precede registration of its dependencies.

Sequence, Graph, statistical State methods and model inference are outside this contract.

## Aggregation

| Field | Requirement and meaning |
| --- | --- |
| `method` | Required: `count`, `sum`, `avg`, `min`, `max`, `distinct`, `stddev`, `median` or `percentile`. Backend capability checks also apply. |
| `datasource` | Required logical datasource name. |
| `entity` | Required table/entity name. |
| `dimension` | Required field used for an equality filter. |
| `dimension_value` | Required string literal, event path or template; see templates below. |
| `field` | Required for every method except `count`; `count` counts rows and does not use this field. |
| `window` | Optional relative duration; omission selects all history, subject to other filters. |
| `timestamp_field` | Optional time column, default `event_timestamp`; used when a window is present. |
| `when` | Optional row filter: one predicate or a flat `all` list. |
| `percentile` | Integer from 0 to 100 for `percentile`; defaults to 50. It has no effect on other methods. |

`dimension: user_id` with `dimension_value: "${event.user.id}"` adds
`WHERE user_id = <resolved value>`. It does not generate `GROUP BY` or return one row
per entity. Each Feature returns one aggregate value for the selected entity.
`distinct` counts distinct field values. Other methods use the datasource's aggregate
semantics; SQL aggregates ignore null inputs. With no matching SQL rows, count and
distinct return 0; sum, avg, min, max and statistical aggregates can return null.

Method names do not guarantee datasource availability. A host binding must support the
requested method; an unsupported method is an error.

### Row filters and templates

The left side of a `when` predicate selects a datasource field, without an `event.`
prefix. Dot-separated JSON field access depends on the datasource. The right side
supplies a value; it is not a general Rule expression.

- Comparisons: `==`, `!=`, `>`, `>=`, `<`, `<=`, `in`, `not in`.
- String predicates: `contains`, `starts_with`, `ends_with`, `matches`, subject to
  backend support. State has narrower filter support, described below.
- `all` combines a flat list of predicates. `any`, `not` and nested groups are rejected.
  Put separate predicates in `all` rather than combining them with `AND` or `OR` text.
- A complete `${event.path}` value, optionally quoted, resolves the request value
  with its type intact. Nested paths are traversed in full; a similarly named leaf
  elsewhere in the request is not a substitute. The legacy `{event.path}` spelling
  remains accepted in filters.
- For example, `amount > ${event.threshold}` compares with a request number;
  `country == "${event.country}"` compares with a request string.
- Partial string interpolation is rejected in filters. Templates inside literal
  arrays are also rejected; use a whole-array value such as `${event.countries}`.
- Missing template values fail before the query. Malformed placeholders are errors,
  not string literals or permission to remove a filter.

`dimension_value` and Lookup `key` use string templates: a bare `event.user.id`
reads the event path; `${event.user.id}` can also appear inside a larger string,
such as `customer:${event.user.id}`. Multiple substitutions are supported and inserted
values are not scanned again. Strings, finite numbers and booleans are converted to
text. Missing paths, null, arrays and objects are errors. Use `${...}` in these fields;
the legacy `{event.path}` filter alias does not apply to string templates.

### Time windows

| Unit | Duration |
| --- | --- |
| `s` | Second |
| `m` | Minute |
| `h` | Hour |
| `d` | Fixed 24-hour day |
| `w` | Fixed 7-day week |
| `mo` | Fixed 30 days, not a calendar month |

`window` is a positive integer followed by a unit, such as `30s`, `24h` or `7d`.
`last_` is an optional prefix. Zero, malformed values, `q`, `y` and durations exceeding
signed 64-bit seconds are rejected during validation and checked again before querying.
Only omission permits an unbounded query.

An ordinary SQL/ClickHouse relative query uses the database clock and the interval
`[now - window, now)`: the lower bound is included and the upper bound is excluded.
Future records are excluded. Separate queries may observe different clock instants.
The host can instead execute an explicit fixed-cutoff Feature plan using Unix seconds
`as_of`; its interval is `[as_of - window, as_of)`. The host selects that separate
execution mode explicitly; it is not implied by a Feature declaration.

## State

The implemented method is `time_since`: elapsed time since the **earliest** matching
record, obtained with `MIN(timestamp_field)`. It does not mean time since the last event.

| Field | Requirement and meaning |
| --- | --- |
| `method` | Required; `time_since` for the implemented method. |
| `datasource`, `entity` | Required datasource and table/entity. |
| `dimension`, `dimension_value` | Required entity equality filter and string template. |
| `timestamp_field` | Optional timestamp column, default `event_timestamp`. |
| `unit` | Required: `minutes`, `hours` or `days`; returns whole elapsed units truncated toward zero. |
| `when` | Optional single predicate or flat `all` list; comparison and membership operators only. |
| `fallback` | Optional JSON value used when the timestamp query/calculation fails; YAML null disables fallback. |

`window` is rejected for `time_since`; its query covers all matching history.
The host's UTC clock determines elapsed time. Timestamp text must be parseable as
an ISO timestamp or supported SQL timestamp text; text without an offset is treated
as UTC. A future earliest timestamp can produce a negative elapsed value.

No matching timestamp, an invalid timestamp or a query failure uses an explicit
fallback, otherwise execution fails. Invalid units, templates, filters, missing
bindings and unsupported methods fail without fallback. String-pattern operators
are rejected rather than converted into equality comparisons.

## Expression

An Expression consumes computed Feature values and numeric request fields. It does
not query a datasource or define a window. `expression` supplies the arithmetic;
`method` may be omitted (effective method `expression`).

Supported operators are `+`, `-`, `*`, `/`, `%`, unary minus and parentheses, with
standard arithmetic precedence and left associativity. Decimal and scientific
numeric literals are supported. Functions are `min(a,b)`, `max(a,b)`, `abs(x)`,
`sqrt(x)`, `ceil(x)`, `floor(x)` and `round(x)`.

Bare Feature names and `features.name` create dependencies. `event.nested.field`
reads the request without creating a Feature dependency. Registration rejects invalid
syntax, unsupported paths/operators and function arity. Inputs must be finite numbers
or null. Null propagates; division/remainder by zero returns null. Missing inputs,
wrong types and nonfinite results are errors. This does not extend Core's expression profile.

## Lookup

### Explicit definition

Lookup reads an already computed value. It does not aggregate raw records or create
tables or materialized views. The explicit definition is:

```yaml
features:
  - feature_key: user_transaction_sum_24h
    type: lookup
    datasource: risingwave_features
    lookup:
      method: select
      table: public.user_transaction_metrics
      query_key:
        user_id: "${event.user_id}"
```

| Field | Requirement and meaning |
| --- | --- |
| `feature_key` | Required business identifier, unique within the Feature namespace used for resolution. Rules and dependencies reference this key, for example `features.user_transaction_sum_24h`. It is also the default returned column or Hash field name. |
| `id` | System-generated opaque identifier for management and audit, separate from `feature_key`. Not required in an authored Feature document and never used to infer query fields. |
| `name` | Optional display name in the revised format; changing it does not change references. |
| `type` | `lookup` for reading a stored value. |
| `datasource` | Required host datasource binding. Provider, connection settings and credentials remain in host configuration. |
| `lookup.method` | Required read operation: `select`, `get` or `hget`, subject to connector support. |
| `lookup.table` | Required for `select`; a table, view or materialized view, optionally qualified as `schema.table`. Not used by `get` or `hget`. |
| `lookup.query_key` | Required nonempty column-to-value mapping for `select`; a complete storage-key string template for `get` or `hget`. |
| `lookup.field` | Optional returned column for `select` or Hash field for `hget`; defaults to `feature_key`. Not used by `get`, which returns the stored value. |
| `fallback` | Optional JSON value with the existing missing-value and query-error behavior described below; this revision does not introduce new error-policy fields. |

The outer `feature_key` identifies the Feature; `lookup.query_key` locates its stored
value. Neither is a system-generated `id`. Renaming `feature_key` changes references
and, when `lookup.field` is omitted, changes the column or Hash field that is read.
The `24h` suffix describes the upstream metric; it does not create a query window.

### Table and materialized-view reads

`method: select` applies to RisingWave materialized views and precomputed metrics in
relational database tables or views. The example above reads the column
`user_transaction_sum_24h` from the row whose `user_id` equals the event's user ID.
Changing the datasource selects a different configured provider. Implemented
`select` providers are PostgreSQL and SQLite (`type: sql`) and RisingWave
(`type: feature_store`); all require the `sqlx` build feature. Other providers are
rejected before querying and cannot use fallback.

- `table: public.user_transaction_metrics` explicitly supplies the schema. An
  unqualified table uses the datasource's `options.default_schema`; fail validation
  if no default is available. The initial format allows one or two simple identifier
  components of up to 63 ASCII letters/digits/underscores, starting with a letter
  or underscore; embedded dots, quoted-name syntax and SQL expressions are not accepted.
  The connector quotes each component separately.
- `query_key` keys are literal column names, and values are fixed scalar literals or
  complete `${event.path}` references. References retain their scalar types. Missing
  paths, null, arrays, objects, partial interpolation and unsupported types fail
  before querying. Values are bound as parameters, never interpolated into SQL.
- Multiple query fields are combined with equality and AND. For example, adding
  `tenant_id: "${event.tenant_id}"` locates a per-tenant user metric. This selects a
  precomputed record; it does not request grouping or aggregation.
- The complete query key must identify at most one row. Zero rows use `fallback`,
  or return null when none is configured. Multiple rows are a query error. A found
  SQL NULL stays null and does not activate fallback.
- Omitted `lookup.field` selects the column named exactly by `feature_key`.
  An explicit `lookup.field: transaction_sum_24h` supports a different existing
  column name. A nonexistent column is an error, never a reason to guess another
  field or return a missing-row result.

### Redis reads

For `get`, `query_key` is the complete Redis key. The connector must not add the
Feature key or a namespace implicitly:

```yaml
features:
  - feature_key: user_transaction_sum_24h
    type: lookup
    datasource: redis_features
    lookup:
      method: get
      query_key: "user:${event.user_id}:user_transaction_sum_24h"
```

For `hget`, `query_key` selects the Hash and `field` selects its member. Omitting
`field` reads the member named by `feature_key`:

```yaml
features:
  - feature_key: user_transaction_sum_24h
    type: lookup
    datasource: redis_features
    lookup:
      method: hget
      query_key: "user:${event.user_id}:metrics"
```

Redis methods require the `redis` build feature and a Redis Feature Store binding.
Redis key templates support `${event.path}` interpolation inside strings. A bare
string is always a literal storage key, not an implicit event reference. Missing paths, null,
arrays and objects fail before querying; scalar substitutions produce text.
`get` and `hget` reject `table`; `get` also rejects `field`. A missing Redis key or
Hash member follows the missing-value behavior; an unavailable connection is an
error, not a missing value.

### Implementation and migration

The parser, serializer, registry, static authoring schema and connector requests
support the explicit format. Lookup requires `feature_key` with nested `lookup`,
or legacy `name` with top-level `key`; mixed forms are rejected. New-format
aggregation, state and expression definitions also accept `feature_key`, with
`name` reserved for display metadata. Serialization preserves the chosen identity
format and the complete Lookup configuration. Rust SDK `FeatureDefinition.name`
continues to hold the reference key for compatibility; `feature_key()` exposes that
meaning, while `identity` retains the optional display name and system ID.

Migration maps the old reference `name` to `feature_key`. RisingWave mappings move
their schema/view into `lookup.table`, their key column and old key template into
`lookup.query_key`, and their value column into `lookup.field` only when it differs
from `feature_key`. The revised query has one authoritative definition rather than
requiring a second per-Feature mapping in datasource configuration. Redis migration
must preserve the actual full key, including any old namespace and Feature prefix;
copying the old entity key alone would change the storage location.

Regression coverage includes serialization and identity resolution, default and
overridden return fields, composite keys, parameter binding, invalid identifiers,
missing/duplicate/null results, query errors, Redis GET/HGET commands, and host row
scopes. PostgreSQL and RisingWave backend acceptance uses isolated test schemas.
Existing legacy fixtures remain as compatibility coverage; RisingWave quickstart
and E2E examples use explicit Lookup. Freshness and strict Core boundaries remain unchanged.

Explicit Lookup caches found values (including null) with the datasource TTL:
Redis uses `default_ttl`, and SQL/RisingWave use `query_cache_ttl_secs`. Zero disables
caching. Cache identity includes method, table/key, return field, query values and
host scope; misses and failures are not cached. Host SQL row scopes also constrain
explicit Lookup. Each lookup is bounded by the datasource query timeout.

### Current runtime Lookup (legacy format)

The following fields and behavior describe the implemented format only.

| Field | Requirement and meaning |
| --- | --- |
| `datasource` | Required logical Feature Store binding. |
| `key` | Required string template for the entity key, not a complete physical Redis key. |
| `fallback` | Optional JSON value; omission or YAML null means no explicit fallback. |

The Feature name and resolved entity key are passed separately to the store.
Mapping this pair to a physical storage key is the host binding's responsibility.
A found value is returned unchanged. A missing key returns an explicit fallback,
or null if none is configured. A store query failure uses an explicit fallback;
without one it propagates as an execution error. An unavailable Redis connection
is a store error, not a missing key. Invalid configuration, missing bindings and key
template errors fail before lookup and never use fallback. Fallback objects and arrays
retain their JSON types and are not interpolated or mapped.

#### Current runtime RisingWave materialized views

A Lookup can read a precomputed column directly from a RisingWave materialized view
through a host `feature_store` binding with provider `risingwave`. The runtime needs
the `sqlx` build feature. No Redis or HTTP service is required.

```yaml
features:
  - name: user_txn_count_1h
    type: lookup
    datasource: rw_features
    key: "${event.user.id}"
```

The host maps `user_txn_count_1h` to a schema, view, key column and value column.
The connector binds the resolved key as a query parameter and returns one value.
No row means missing; a row containing SQL NULL is a found null value and does not
activate fallback. Multiple matching rows are a query error. Missing mappings and
invalid entity key types fail before querying and cannot use fallback.

RisingWave maintains the computation independently of decision requests. The window
and filters belong to the materialized view definition; `lookup` does not accept
`window`, `when` or an `as_of` cutoff. Its result reflects the materialized state
visible to the query, which may not include the current request event. Separate
Feature lookups are separate queries and do not guarantee a shared snapshot.

RisingWave Lookup caching is disabled by default. The host can explicitly accept
stale values using `query_cache_ttl_secs`; Redis `default_ttl` and `namespace` do not
apply to this provider. Mapping fields and connection settings belong to host
configuration. This is an online extension; strict Core still requires the host
to supply values as declared event inputs.

See [Rule](rule.md), [Context](context.md) and [Expression](expression.md) for the
separate condition and input contracts.

## Revision History

| Date | Changes |
| --- | --- |
| 2026-11-02 | Implement and document `feature_key` identity, explicit select/get/hget Lookup, default return fields, host scope/cache behavior and legacy migration. |
