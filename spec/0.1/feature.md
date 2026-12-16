# Codel Feature

A Feature supplies a named value. Choose one operator per Feature.
`aggregate`, `temporal` and `lookup` read a named `provider`. An
`expression` computes a value locally from facts and other Features.
Use [Feature groups](#feature-groups) to share a row source across queries.

## Identity and dependencies

Use a nonempty `feature` or `feature_group` sequence, or both.
Each group also uses `feature` for its members. Import either form through
`import.features`.

Each [source Feature](schema/authoring.json#/definitions/sourceFeature)
requires a unique [`id`](overall.md#document-and-resource-constraints).
Use `feature.<id>` in conditions and the ID in `dependencies`.
The optional `name` and `description` have no effect on lookup fields,
expressions or provider selection. Reject the former `feature_key` field.

Other optional fields include `tags`, `version` (item revision, default
`"1.0"`, independent of the Registry's `codel`), `dependencies` and
`enabled` (default true).
Build each dependency list from the declared sequence followed by
arithmetic references in left-to-right source order. Keep each ID's
first occurrence. Reject cycles and unresolved dependencies even for
disabled Features. Limit the longest dependency path to 128 Features,
including both endpoints and disabled nodes. Check cached subgraphs at
their full depth. Reject cycles and excessive depth with `E_INVALID_GRAPH`.
Visit dependencies depth first in this order before
computing an enabled Feature. Stop at the first failure. A disabled Feature returns null
without computing dependencies. A missing dependency at evaluation is an error.

On first use, evaluate the Feature and its dependencies. Reuse the resulting
value, including null or a fallback, by Feature ID for the whole request.
This includes repeated direct reads and child calls. A skipped read causes
no query. For example, `feature.score != null && feature.score > 60` observes
one value. This request lifetime is independent of any provider cache.

## Field selection

Put identity, metadata, `dependencies`, `enabled`, `provider` and any
`fallback` on the Feature. Put the calculation under exactly one operator.
A standalone query requires a nonblank provider. Only `temporal` and
`lookup` accept a fallback. An expression rejects a provider.

| Operator | Required fields | Optional fields |
|---|---|---|
| `aggregate` | `method`, `from`, `by`, and `field` except for COUNT | `where`, `window`, `available_at`, `percentile`, ignored `field` on COUNT |
| `temporal` | `method: TIME_SINCE`, `from`, `by`, `unit` | `where`, `on`, `available_at` |
| `lookup` with SELECT | `method`, `from`, `by` | `field` |
| `lookup` with GET or HGET | `method`, `key` | `field` for HGET only |
| `expression` | A nonblank arithmetic expression string | None |

### Collection example

Assume a required string `facts.customer_id`. Count orders, measure
account age, compute a rate and fetch a stored label.

```yaml
feature:
  - id: orders_24h
    provider: history
    aggregate:
      method: COUNT
      from: orders
      by:
        customer_id: "${facts.customer_id}"
      window:
        size: 24h
        on: placed_at

  - id: age_days
    provider: history
    fallback: 0
    temporal:
      method: TIME_SINCE
      from: customers
      by:
        customer_id: "${facts.customer_id}"
      on: created_at
      unit: DAYS

  - id: orders_per_hour
    expression: feature.orders_24h / 24

  - id: tier
    provider: profiles
    fallback: "unknown"
    lookup:
      method: GET
      key: ${facts.customer_id}
```

Use `when: feature.orders_24h >= 10` in a Rule. A Feature row
predicate goes in `where`. A lookup fallback cannot replace a found null.

## Feature groups

A [group](schema/authoring.json#/definitions/featureGroup) declares an
`id`, a `provider`, a `source` and a nonempty `feature` sequence. Give
each group a unique ID across the resolved policy. Optional `name` and
`description` belong to the group. Each member is an
ordinary Feature in the global Feature namespace. Read
`feature.declines_10m` directly and use `import.features` across files.

```yaml
feature_group:
  - id: card_velocity
    provider: card_pg

    source:
      from: card_attempts
      by:
        subject: ${facts.subject}
      timestamp: occurred_at

    feature:
      - id: attempts_10m
        aggregate:
          method: COUNT
          window: 10m

      - id: attempts_1h
        aggregate:
          method: COUNT
          window: 1h

      - id: declines_10m
        aggregate:
          method: COUNT
          window: 10m
          where: status == "declined"

feature:
  - id: decline_ratio
    expression: feature.declines_10m / feature.attempts_10m
```

- Require `source.from` and `source.by`. Optional `timestamp` defaults to
  `event_timestamp`. Optional `available_at` names a visibility timestamp.
- Members use `aggregate` or `temporal`. Omit inherited fields and use
  a duration string for each aggregate window. Reject member overrides
  of the provider, entity, dimensions or time fields.
- Combine `source.where` and member `where` with AND, preserving predicate
  order within each. A missing filter contributes no conditions.
- Expand each member before checking references. A group gives no implicit
  dependencies or shared query results. In this example a read of
  `decline_ratio` skips `attempts_1h`. Repeated reads reuse the individual
  Feature's request cache.
- Reject duplicate group IDs and duplicate Feature IDs across
  members, standalone declarations and imported files with `E_DUPLICATE_ID`.
  Limit additional copies of shared source data to 16 MiB per resolution
  (`E_IMPORT_LIMIT`). For each group, charge the compact JSON byte length of
  `source` plus the UTF-8 length of `provider` for every member after the first.

## Normalization

The compiler also accepts the [flat declarations](schema/external.json#/definitions/feature)
with explicit `type`. Use one spelling per Feature. The rules below use the
normalized field names. Normalization preserves identity, metadata and typed
values and produces one declaration per Feature. Original source bytes still determine the revision.

| Source | Normalized form |
|---|---|
| `aggregate`, `temporal`, `lookup`, `expression` | `type` is AGGREGATION, TEMPORAL, LOOKUP or EXPRESSION, respectively |
| Aggregate and temporal `from`, `where`, `available_at` | `entity`, `when`, `available_at_field` |
| Aggregate `window: {size: 10m, on: at}` | `window: 10m`, `timestamp_field: at`. A duration alone uses the default timestamp outside a group. |
| Temporal `on` or group `source.timestamp` | `timestamp_field` |
| SELECT `from` and `by` | `lookup.table` and `lookup.query_key` |
| GET or HGET `key` | `lookup.query_key` |

For aggregate and temporal queries, `by` maps one or more column identifiers
to equality bindings. One entry supplies `dimension` and `dimension_value`.
For multiple entries require a whole scalar fact substitution for each
value. Sort keys in ASCII order. Use the first as the provider dimension
and prepend the remaining equalities to the row filters in that order.
The following mapping selects the `region` dimension and adds `user == facts.user`.

```yaml
by:
  user: "${facts.user}"
  region: "${facts.region}"
```

Resolve fact values at execution. SELECT uses all its keys as SQL key columns.

## Aggregation

Aggregation and [temporal Features](#temporal) require `provider`, `entity`, `dimension`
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
predicate strings. The left operand names a provider field. Nested JSON
access depends on the provider. Use `==`, `!=`, `>`, `>=`, `<`, `<=`, `in`
or `not in`. Aggregation also accepts `contains`, `not contains`, `starts_with`,
`ends_with` and `matches` where supported. For `contains` and `not contains`,
use a scalar operand on the right. The provider field on the left selects
substring search or array element comparison as in [membership](expression.md#membership). Reject nested groups, `any`, `not` and
compound predicate text.

Use a literal (including negative numbers) or a bare typed `facts.path`
on the right of a predicate. Order comparisons require numbers.
A missing field never matches. For present fields, `status == null`
matches only null and `status != null` matches only non-null scalars.
A null field fails every other predicate, including `!= "paid"` and
`not in` and `not contains`. Null tests on objects or arrays raise `E_TYPE`.

For aggregation filters, use `matches` in place of `regex`. It accepts
a string literal or a string fact path. Apply the [regex search rules
and limits](expression.md#string-operators) to both. Check literal patterns
at compilation and resolved patterns before querying.

Quoted paths are literal text. The right operand of `in` or `not in` must be a homogeneous literal
array or a declared scalar array, as in `status in facts.settled_statuses`.
Check element compatibility even for empty arrays. An empty array makes
`in` false and `not in` true. Reject templates in predicates.

For `dimension_value` and Lookup key components, write
`${facts.customer_id}` to preserve the fact type. Each substitution
must contain a single scalar fact path. Bare `facts.customer_id` is
literal text here. Dimensions and keys for `GET` and `HGET` also accept text such as
`"customer-${facts.customer_id}"`. Follow the [value rules](expression.md#value-expressions-and-interpolation)
for quoting, escaping and rendering. SQL column values allow only
literals or a whole fact substitution. Reject missing or non-scalar
inputs before querying.

For an integer `facts.customer_id` of `42`, the template above produces
the string `"customer-42"`. A whole `${facts.customer_id}` preserves the
integer, which is valid for a dimension but invalid as a `GET` or `HGET` key.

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
times on matching rows fail with `E_AS_OF_UNAVAILABLE`.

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

A `temporal` Feature reads historical timestamps.

`method: TIME_SINCE` measures elapsed time from the **earliest** matching
timestamp across all history. Reject `window`. The required `unit`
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
`EXPRESSION`. No provider or window applies. Use the [expression tokens](expression.md#operator-precedence)
for numbers, identifiers and paths.

```text
formula = term { ("+" | "-") term }
term    = factor { ("*" | "/" | "%") factor }
factor  = number | ["feature."] identifier | "facts." path
        | "-" factor | "(" formula ")" | function "(" formula ["," formula] ")"
```

Bare Feature IDs and `feature.<id>` create dependencies. `facts.path`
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

Lookup reads a precomputed value from a required `provider`. It accepts
no `when`, `window` or `as_of`. Each query sees the materialized state
available to it. Separate queries need not share a snapshot. A historical
read requires a suitable host snapshot or recorded observation.

### Lookup keys and fields

The Feature `id` identifies the value in the policy. Use `feature.<id>`
in a condition and the ID in `dependencies`. The nested
[`lookup`](schema/authoring.json#/definitions/lookup) selects the source
record and the value to return. Neither `key` nor `by` defaults to `id`.
The display `name` never supplies a query input.

| `lookup.method` | Required record selector | Value returned | Forbidden inputs |
|---|---|---|---|
| `GET` | `key` identifies a stored value | The entire stored value | `field`, `from`, `by` |
| `HGET` | `key` identifies a Hash | The member named by `field`, defaulting to the Feature `id` | `from`, `by` |
| SQL `SELECT` | `from` names the table or view. A nonempty `by` maps column names to equality values. | The column named by `field`, defaulting to the Feature `id` | `key` |

An explicit `field` takes precedence. The default applies only when the
declaration omits `field`. A missing Hash member or SQL column never causes
a second lookup using `id`. Renaming `id` changes an implicit member or
column name. It leaves an explicit `field`, the lookup `key` and SQL `by`
conditions unchanged.

```yaml
feature:
  - id: user_transaction_sum_24h
    provider: risingwave_features
    lookup:
      method: SELECT
      from: public.user_transaction_metrics
      by:
        user_id: "${facts.user_id}"
```

Here `user_id` selects the row and `user_transaction_sum_24h` is the
selected column. Adding `field: total_24h` under `lookup` selects
`total_24h` while the policy still reads `feature.user_transaction_sum_24h`.

For `SELECT`, use `schema.table` or a table with a configured default schema.
Resolve `by` entries in ascending ASCII column order. All equalities must
hold within the host's row scope. Each value is a scalar literal or a whole
fact substitution such as `${facts.user_id}`. Reject mixed text interpolation.
Each column, table component and selected field matches
`^[A-Za-z_][A-Za-z0-9_]{0,62}$`. Check the effective field at compile time,
including a defaulted Feature ID. A missing column is a query error.

For `GET` and `HGET`, `key` must resolve to a nonempty string. Use a literal,
a template such as `"user:${facts.user_id}"` or a whole string fact binding.
Codel adds no implicit prefix or ID. A provider may prepend a configured
`key_prefix` to the resolved key. The prefix never applies to `field`.

The compiler normalizes `from` to `table` and `by` or `key` to `query_key`.
The [normalized form](schema/external.json#/definitions/lookupQuery) uses
the same field defaults.

### Lookup results

| Condition | Result |
|---|---|
| Found value, including SQL NULL | Return unchanged. |
| No row, missing key or missing Hash member | Return `fallback` if configured, otherwise null. |
| Multiple rows, query error or unavailable connection | Return `fallback` if configured, otherwise fail. |
| Invalid configuration, binding, provider, mapping or template | Fail before querying without fallback. |

An omitted or null `fallback` disables fallback. Preserve JSON types without
interpolation. Bound each query by the provider timeout. Cache only found
values, including null. Reuse requires the same access scope, provider binding,
method and all resolved query inputs, including their types.
Cache expiration cannot change a value already observed in this request.

### Query failures

For Lookup and Temporal, a provider reporting a query failure
(`E_PROVIDER`), connection or transfer failure (`E_TRANSPORT`), or
deadline expiry (`E_TIMEOUT`) uses the configured non-null fallback.
Without a fallback, propagate the original error. These rules do not
change [Service recovery](service.md#selective-fallback).

A missing historical snapshot (`E_AS_OF_UNAVAILABLE`), invalid binding
(`E_BINDING`) or exhausted budget (`E_EXECUTION_LIMIT`) always stops
evaluation. A malformed success envelope also fails without recovery. A valid Lookup
that finds a null returns null. Temporal timestamp parsing failures
follow the separate [Temporal rules](#temporal).
