# Codel Feature

A Feature supplies a named value through aggregation, elapsed-time calculation,
arithmetic or lookup. A `datasource` names a host binding. Reading a
precomputed request field through `facts` performs no query.

## Identity and dependencies

Declare a nonempty `features` sequence.
Each [Feature](schema/external.json#/definitions/feature) declares
`type` (`AGGREGATION`, `TEMPORAL`, `EXPRESSION` or `LOOKUP`) and a reference
key unique in the resolved Feature namespace.

- With `feature_key`, use this identifier for `feature.<key>` and dependencies.
  `name` is optional display text and `id` is an optional opaque system ID.
- Without `feature_key`, `name` is the required reference key and `id` is
  forbidden. Preserve the chosen form during serialization.

Optional fields include `description` (default empty), `tags`, `version`
(item revision, default `"1.0"`, independent of the Registry's `codel`), `dependencies` and `enabled` (default true).
Build each dependency list from the declared sequence followed by
arithmetic references in left-to-right source order. Keep each key's
first occurrence. Reject cycles and unresolved dependencies even for
disabled Features. Limit the longest dependency path to 128 Features,
including both endpoints and disabled nodes. Check cached subgraphs at
their full depth. Reject cycles and excessive depth with `E_INVALID_GRAPH`.
Visit dependencies depth first in this order before
computing an enabled Feature. Stop at the first failure. A disabled Feature returns null
without computing dependencies. A missing dependency at evaluation is an error.

On first use, evaluate the Feature and its dependencies. Reuse the resulting
value, including null or a fallback, by reference key for the whole request.
This includes repeated direct reads and child calls. A skipped read causes
no query. For example, `feature.score != null && feature.score > 60` observes
one value. This request lifetime is independent of any datasource cache.

## Field selection

Each item uses one row below in addition to the common fields. Names and paths are nonblank strings.
When `name` is the reference key it must be a single identifier. `description` and item `version` are
strings, `enabled` is Boolean and `tags` and `dependencies` are arrays
of nonblank strings. Each dependency names a Feature by its reference
key, a single identifier. Use `import.features` for dependencies
declared in another file.

| `type` | Required beyond identity and type | Additional fields | Result |
|---|---|---|---|
| `AGGREGATION` | `method`, `datasource`, `entity`, `dimension`, `dimension_value`, `field` except for `COUNT` | `window`, `when`, `timestamp_field`, `percentile`, ignored `field` on `COUNT` | Integer count or datasource aggregate, possibly null |
| `TEMPORAL` | `method: TIME_SINCE`, `datasource`, `entity`, `dimension`, `dimension_value`, `unit` | `when`, `timestamp_field`, `fallback` | Whole elapsed units or configured fallback |
| `EXPRESSION` | `expression` | `method: EXPRESSION` | Numeric or null |
| `LOOKUP` | `datasource`, `lookup` | `fallback` | Stored value, fallback or null |

### Collection example

Assume a required string `facts.customer_id`. This collection counts
orders, calculates elapsed days, derives a value and looks up a label.

```yaml
features:
  - name: orders_24h
    type: AGGREGATION
    method: COUNT
    datasource: history
    entity: orders
    dimension: customer_id
    dimension_value: ${facts.customer_id}
    window: 24h
  - name: age_days
    type: TEMPORAL
    method: TIME_SINCE
    datasource: history
    entity: customers
    dimension: customer_id
    dimension_value: ${facts.customer_id}
    timestamp_field: created_at
    unit: DAYS
  - name: orders_per_hour
    type: EXPRESSION
    expression: feature.orders_24h / 24
  - name: tier
    type: LOOKUP
    datasource: profiles
    lookup:
      method: GET
      query_key: ${facts.customer_id}
    fallback: "unknown"
```

In a Rule use `when: feature.orders_24h >= 10`. Reject `features.orders_24h`,
a `window` on `age_days`, a `when` on `tier` or a `vars` reference in
`orders_per_hour`. A lookup fallback cannot replace a found null. See
[dynamic scalar checks](expression.md#missing-and-dynamic-values).

## Aggregation

Aggregation and [temporal Features](#temporal) require `datasource`, `entity`, `dimension`
and `dimension_value`. Select rows where the dimension equals the resolved
value. This yields one result without grouping. Both support `when` and
`timestamp_field` (default `event_timestamp`).

| `method` | Semantics |
|---|---|
| `COUNT` | Count rows. Ignore `field`. |
| `DISTINCT` | Count distinct values of the required `field`. |
| `SUM`, `AVG`, `MIN`, `MAX`, `STDDEV`, `MEDIAN`, `PERCENTILE` | Aggregate the required numeric `field` as defined below. |

Use `timestamp_field` for windowed aggregation. The optional `percentile` is an integer from 0 to 100 (default 50) and
affects only the corresponding method. Reject unsupported methods. All
field aggregates ignore null inputs. With no matching rows, `COUNT` is zero.
With no non-null observations, `DISTINCT` is zero and every numeric aggregate
returns null, including `SUM`. For three matching rows with a null field in
each, `COUNT` is 3, `DISTINCT` is 0 and `AVG` is null.

The order of rows must not change a result. For `SUM` of integers,
accumulate exactly and check the exact integer range on the final result.
For a mixed or binary64 sum, round the exact sum once to binary64.
For `AVG`, divide the exact sum by the number of observations before
rounding. For `STDDEV`, compute the exact population variance, round it
to binary64, then take its square root. One value gives zero. Round to
nearest, ties to even. Nonfinite results raise `E_NUMBER_OVERFLOW`.
For example, every permutation of `[1e16, 1.0, -1e16]` sums to 1.0.

For percentile `p`, sort ascending and linearly
interpolate at zero-based index `(n - 1) * p / 100`. Median uses 50.
Bindings must honor the selected method or report `E_BINDING`.

### Row filters and templates

`when` accepts one predicate string or a flat, nonempty `all` list of
predicate strings. The left operand names a datasource field. Nested JSON
access depends on the provider. Use `==`, `!=`, `>`, `>=`, `<`, `<=`, `in`
or `not in`. Aggregation also accepts `contains`, `starts_with`, `ends_with`
and `matches` where supported. Reject nested groups, `any`, `not` and
compound predicate text.

Use a literal (including negative numbers) or a bare typed `facts.path`
on the right of a predicate. Order comparisons require numbers.
A missing field never matches. For present fields, `status == null`
matches only null and `status != null` matches only non-null scalars.
A null field fails every other predicate, including `!= "paid"` and
`not in`. Null tests on objects or arrays raise `E_TYPE`.

For aggregation filters, use `matches` in place of `regex`. It accepts
a string literal or a string fact path. Apply the [regex search rules
and limits](expression.md#string-operators) to both. Check literal patterns
at compilation and resolved patterns before querying.

Quoted paths are literal text. Membership requires a homogeneous literal
array or a declared scalar array, as in `status in facts.settled_statuses`.
Check element compatibility even for empty arrays. An empty array makes
`in` false and `not in` true. Reject templates in predicates.

For `dimension_value` and Lookup key components, write
`${facts.customer_id}` to preserve the fact type. Each substitution
must contain a single scalar fact path. Bare `facts.customer_id` is
literal text here. Dimensions and Redis keys also accept text such as
`"customer-${facts.customer_id}"`. Follow the [value rules](expression.md#value-expressions-and-interpolation)
for quoting, escaping and rendering. SQL column values allow only
literals or a whole fact substitution. Reject missing or non-scalar
inputs before querying.

See [payment Features](../../examples/fraud/payment/online/features.yaml).

### Time windows

Omitting `window` removes the lower time bound. Include only history
visible at the evaluation cutoff, subject to the other filters. Otherwise
supply a positive integer without leading zeros followed by `s`, `m`, `h`, `d`, `w` or `mo`, optionally
prefixed with `last_`. A day is 24 hours, a week 7 days and a month 30 days.
Reject malformed windows and durations exceeding signed 64-bit seconds
during validation and before querying.

For aggregation and temporal rows, an optional `available_at_field`
names the actual publication timestamp. Accept integer UTC Unix seconds or
the supported timestamp strings. Exclude rows published after the evaluation
instant, even if the event occurred earlier. Missing or invalid publication
times on matching rows fail with `E_AS_OF_UNAVAILABLE`. A pushed aggregate
must enforce the same cutoff in its query.

Use the half-open interval `[as_of - window, as_of)`. Include the lower
boundary and exclude the cutoff itself. The binding specifies deduplication,
late-record handling and any separate treatment of the current request.

### Evaluation time

The host captures the UTC instant `as_of` once at request start or supplies
a fixed historical instant. Use it for every window and elapsed-time
calculation, including child calls. No policy field selects this instant.
A query must not advance the cutoff by reading its own clock.

For a historical evaluation, require the binding to honor the cutoff.
A current Lookup or late-arriving row cannot establish what was visible
at a past instant. If historical visibility is required and unavailable,
fail with `E_AS_OF_UNAVAILABLE`.

## Temporal

A `type: TEMPORAL` Feature reads historical timestamps. Use [State](state.md)
to store and update a value across requests.

`method: TIME_SINCE` measures elapsed time from the **earliest** matching
timestamp across all history. Reject `window`. A cooldown since the latest
change needs a separately supplied latest timestamp. The required `unit`
is `MINUTES`, `HOURS` or `DAYS`. Subtract the earliest timestamp visible
in the source snapshot from [`as_of`](#evaluation-time) and truncate toward
zero in the declared unit. Preserve fractional seconds through subtraction
(up to nanosecond precision). An elapsed 59.1 seconds is zero whole minutes.
A future timestamp in that snapshot may yield a negative result. Accept ISO or supported
SQL timestamp text and interpret missing offsets as UTC.

If no timestamp matches, parsing or calculation fails, or the query fails,
return the configured integer `fallback` or fail. Invalid units, filters,
templates, bindings and unsupported methods fail without fallback.
See [query failures](#query-failures) for the handling of provider errors.

## Expression

`expression` supplies numeric arithmetic. Optional `method` defaults to
`EXPRESSION`. No datasource or window applies. Use the [expression tokens](expression.md#operator-precedence)
for numbers, identifiers and paths.

```text
formula = term { ("+" | "-") term }
term    = factor { ("*" | "/" | "%") factor }
factor  = number | ["feature."] identifier | "facts." path
        | "-" factor | "(" formula ")" | function "(" formula ["," formula] ")"
```

Bare Feature names and `feature.name` create dependencies. `facts.path`
reads a numeric input. The table defines `function` and its required arity.

| Functions | Arguments and result |
|---|---|
| `min`, `max` | Two numbers. Return the smaller or larger value. |
| `abs`, `sqrt` | One number. Return absolute value or square root. |
| `ceil`, `floor`, `round` | One number. Round up, down or to nearest with ties away from zero, respectively. |

Reject invalid syntax, paths, functions and arity at registration.
Evaluate arithmetic operands and function arguments left to right.
Operands must be finite numbers or null. Null propagates after evaluating
the operands. Use the [numeric rules](expression.md#types-and-errors) for remainder and rounding. Division or
remainder by zero returns null in Feature arithmetic. Ordinary expressions raise `E_DIVISION_BY_ZERO`. Missing inputs,
wrong types and nonfinite results such as `sqrt(-1)` are errors.

## Lookup

Lookup reads a precomputed value from a required `datasource`. It accepts
no `when`, `window` or `as_of`. Each query sees the materialized state
available to it. Separate queries need not share a snapshot. A historical
read requires a suitable host snapshot or recorded observation.

Every Lookup declares a nested `lookup` object. Its `method` selects
the operation and `query_key` supplies the key. Resolve its input
bindings in ascending ASCII column order before querying.

```yaml
features:
  - feature_key: user_transaction_sum_24h
    type: LOOKUP
    datasource: risingwave_features
    lookup:
      method: SELECT
      table: public.user_transaction_metrics
      query_key:
        user_id: ${facts.user_id}
```

| Method | Query and return value |
|---|---|
| `SELECT` | PostgreSQL, SQLite or RisingWave. Require `table` and a nonempty `query_key` mapping. Return `field`, defaulting to the Feature reference key. |
| `GET` | Redis. Use the complete string `query_key` and return its stored value. Reject `field` and `table`. |
| `HGET` | Redis. Use `query_key` for the Hash and `field` for its member, defaulting to the Feature reference key. Reject `table`. |

For `SELECT`, use `schema.table` or a table with a configured default schema.
Treat `query_key` keys as literal column names. Each column, table
component and selected field matches `^[A-Za-z_][A-Za-z0-9_]{0,62}$`.
Check the effective field at compile time, including a defaulted Feature key.
Quote table components separately. Bind scalar values as query parameters,
combine column equalities with AND and apply host row scopes. Reject text
interpolation in SQL keys. A missing column is a query error.

Redis keys must resolve to nonempty strings. Use a literal, a text
template or a typed string fact binding. Add no implicit prefix.

### Lookup results

| Condition | Result |
|---|---|
| Found value, including SQL NULL | Return unchanged. |
| No row, missing key or missing Hash member | Return `fallback` if configured, otherwise null. |
| Multiple rows, query error or unavailable connection | Return `fallback` if configured, otherwise fail. |
| Invalid configuration, binding, provider, mapping or template | Fail before querying without fallback. |

An omitted or null `fallback` disables fallback. Preserve JSON types without
interpolation. Bound each query by the datasource timeout. Cache only found
values, including null. Scope cache entries by host access scope, datasource
binding and method. For SQL include the resolved table, selected field and
all column names paired with their typed values in ASCII column order.
For Redis include the exact key and, for `HGET`, the resolved member.
The host sets cache lifetimes. Expiration never changes an observation already made in this request.

### Query failures

For Lookup and Temporal, a provider reporting a query failure
(`E_PROVIDER`), connection or transfer failure (`E_TRANSPORT`), or
deadline expiry (`E_TIMEOUT`) uses the configured non-null fallback.
Without a fallback, propagate the original error. These rules do not
change [Service recovery](service.md#selective-fallback).

A missing historical snapshot (`E_AS_OF_UNAVAILABLE`), invalid binding
(`E_BINDING`) or exhausted budget (`E_EXECUTION_LIMIT`) always stops
evaluation. Preserve these errors across SDK and native boundaries. A
malformed success envelope also fails without recovery. A valid Lookup
that finds a null returns null. Temporal timestamp parsing failures
follow the separate [Temporal rules](#temporal).
