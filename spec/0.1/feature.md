# Codel Feature

A Feature supplies a named value. Choose one operator per Feature.
For `aggregate`, `temporal` and `lookup`, `from` selects a
[catalog entry](overall.md#external-capabilities) in `feature_sources`.
Several Features can read the same source using different operators.
An `expression` computes a value locally from facts and other Features.
Use [Feature groups](#feature-groups) to share a row source across queries.

Check the [external contract](contracts.md#feature) when a catalog is supplied.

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
value, including null, by Feature ID for the whole request.
This includes repeated direct reads and child calls. A skipped read causes
no query. For example, `all: [feature.score != null, feature.score > 60]` observes
one value. This request lifetime is independent of any provider cache.

## Guarding nullable values

A Feature's result type describes non-null values. Disabled Features,
Lookup, Temporal and numeric field aggregates can return null. Enabled
`COUNT` and `DISTINCT` always return integers. A formula can return null
through an operand or a zero divisor. A dependency used only for ordering
does not propagate null.

Use `feature.spent > 100` directly. A null value makes this comparison
false. See [null comparisons](expression.md#null-comparisons). An ordering
comparison that succeeds proves both operands non-null. A failed one
provides no such proof.

[Arithmetic propagates null](expression.md#null-arithmetic), so
`feature.spent + facts.amount > 100` also returns false on a null sum.
Guard a consumer that needs a concrete value, such as a membership test,
or handle missing data in an earlier decision row. A positive row count
does not prove a non-null `SUM`, since every matching row can have a null amount.

An analyzer may report [`W_NULLABLE_FEATURE`](errors.md#authoring-warnings)
when it cannot prove safety at a use. Analysis does not evaluate Features,
choose an outcome or change how query failures propagate.

## Field selection

Put identity, metadata, `dependencies` and `enabled` on the Feature.
Choose exactly one operator. Declare `from` beside `id` for all three
external operators. Omit it for `expression`. Reject `fallback` on every
Feature, including group members, even when its value is null.
The following fields go inside the operator.

| Operator | Required fields | Optional fields |
|---|---|---|
| `aggregate` | `method`, `where` | `field`, `window`, `available_at`, `percentile` |
| `temporal` | `method: TIME_SINCE`, `where`, `unit` | `available_at` |
| `lookup` | `where` | `field` |
| `expression` | A nonblank arithmetic expression string | None |

Use `where` to select records and `field` to select a value. For a source
with `fields`, lookups and field aggregates default `field` to the Feature ID.
`COUNT` ignores `field`. Scalar lookups and temporal queries
take no `field`. Reject `by` and `key` on all three operators and group sources.

### Event time

The provider declares exactly one `timestamp` on each logical source that
supports `aggregate` or `temporal`. The [Catalog](contracts.md#reading-a-resource-catalog-entry)
inherits this field from the resource configuration. All queries on that source use it, even
when the same table has several time columns. Never infer a time field
from a name or a row. A missing binding fails with `E_BINDING` before
evaluating rows, even for an empty result.

A Feature selects the source, calculation and optional window. Neither a
Feature nor a group can name or override the event time field. Reject
`aggregate.window.on`, `temporal.on` and `feature_group.source.timestamp`
even when they agree with the source. `available_at` controls publication
visibility independently of event time.

Event times are integer UTC Unix seconds or timestamp strings. Accept
RFC 3339 with an offset and `YYYY-MM-DD HH:MM:SS` or `YYYY-MM-DDTHH:MM:SS`
with optional fractional seconds. Interpret missing offsets as UTC.
The provider converts native database timestamps to these representations
without changing the instant. Apply the same conversion to publication time.

### Collection example

Assume a required string `facts.customer_id`. Count orders, measure
account age, compute a rate and fetch a stored label. Assume the Catalog
publishes `placed_at` as the timestamp for `orders` and `created_at` for `customers`.

```yaml
feature:
  - id: orders_24h
    from: orders
    aggregate:
      method: COUNT
      where: customer_id == facts.customer_id
      window: 24h

  - id: age_days
    from: customers
    temporal:
      method: TIME_SINCE
      where: customer_id == facts.customer_id
      unit: DAYS

  - id: orders_per_hour
    expression: feature.orders_24h / 24

  - id: tier
    from: tier
    lookup:
      where: customer_id == facts.customer_id
```

Use `when: feature.orders_24h >= 10` in a Rule. A Feature row
predicate goes in `where`. Handle an absent value in the [Pipeline](#lookup-results).

## Feature groups

A [group](schema/authoring.json#/definitions/featureGroup) declares an
`id`, a `source` and a nonempty `feature` sequence. Give
each group a unique ID across the resolved policy. Optional `name` and
`description` belong to the group. Each member is an
ordinary Feature in the global Feature namespace. Read
`feature.declines_10m` directly and use `import.features` across files.

```yaml
feature_group:
  - id: card_velocity
    from: card_attempts

    source:
      where: subject == facts.subject

    feature:
      - id: attempts_10m
        aggregate:
          method: COUNT
          window: 10min

      - id: attempts_1h
        aggregate:
          method: COUNT
          window: 1h

      - id: declines_10m
        aggregate:
          method: COUNT
          window: 10min
          where: status == "declined"

feature:
  - id: decline_ratio
    expression: feature.declines_10m / feature.attempts_10m
```

- Require group-level `from` and `source.where`. Optional `source.available_at`
  names a publication time. All members use the source's [event time](#event-time).
- Members use `aggregate` or `temporal`. Omit inherited fields and use
  the same optional [window](#time-windows) as standalone aggregates. Reject member overrides
  of the feature source, dimensions or time fields.
- Combine `source.where` and member `where` with AND, preserving predicate
  order within each. Omit the member filter to use only the shared conditions.
- Expand each member before checking references. A group gives no implicit
  dependencies or shared query results. In this example a read of
  `decline_ratio` skips `attempts_1h`. Repeated reads reuse the individual
  Feature's request cache.
- Reject duplicate group IDs and duplicate Feature IDs across
  members, standalone declarations and imported files with `E_DUPLICATE_ID`.
  Limit additional copies of shared source data to 16 MiB per resolution
  (`E_IMPORT_LIMIT`). For each group, charge the compact JSON byte length of
  `source` for every member after the first.

## Normalization

Write external queries using the operators above. The
[normalized declarations](schema/external.json#/definitions/feature)
are internal. Reject flat external declarations with explicit `type`.
Expansion produces one declaration per Feature. Original source bytes
determine the revision.

| Source | Normalized form |
|---|---|
| `aggregate`, `temporal`, `lookup`, `expression` | Set `type` to AGGREGATION, TEMPORAL, LOOKUP or EXPRESSION, respectively. For an expression also set `method: EXPRESSION`. |
| External Feature `from` | Preserve `from` beside `id`. |
| Aggregate and temporal `where`, `available_at` | `when`, `available_at_field` |
| Aggregate `window: {type: ROLLING, size: 10, unit: MINUTE}` or `window: 10min` | `window: 10min`. The normalized declaration contains no event time selector. |
| Lookup `where` | Map key names to typed operands in `lookup.equals`. |

For aggregate and temporal queries require at least one equality of the
form `column == facts.path` or `column == literal` on a single column.
Use a non-null scalar. In a group this equality must occur in `source.where`.
With a catalog, at least one equality must bind an allowed dimension.
For example, both conditions below constrain the same rows, regardless of order.

```yaml
where:
  all:
    - status == "failed"
    - subject == facts.subject
```

Lower the first eligible equality to `dimension` and `dimension_value`.
Keep all other predicates in `when`, followed by any member predicates.
A provider that needs a specific dimension may use another matching equality
as its access key and must still enforce every condition. In that case,
check the original dimension as the first filter on rows selected by
the access key, before the remaining filters.

## Aggregation

Select rows satisfying all conditions. Return one result without grouping.
Use the source’s [event time](#event-time) for both bounds.

### Aggregate result types

Use the selected field's declared type, including when every `NUMBER`
observation happens to be integral. A numeric result keeps the type below
even when its mathematical value is a whole number. Without a declared
type, a set of non-null numeric inputs has type `INTEGER` if all inputs
are integers, otherwise `NUMBER`.

| Method | Selected input | Non-null result | Empty result |
|---|---|---|---|
| `COUNT` | All matching rows, including rows with null fields | `INTEGER` | `0` |
| `DISTINCT` | Any scalar field, ignoring nulls | `INTEGER` | `0` |
| `MIN`, `MAX`, `SUM` | `INTEGER` | `INTEGER` | null |
| `MIN`, `MAX`, `SUM` | `NUMBER` | `NUMBER` | null |
| `AVG`, `STDDEV`, `MEDIAN`, `PERCENTILE` | `INTEGER` or `NUMBER` | `NUMBER` | null |

`COUNT` ignores `field`. `DISTINCT` counts distinct non-null values.
The optional `percentile` is an integer from 0 to 100 (default 50) and
affects only the corresponding method. Reject unsupported methods. All
field aggregates ignore null inputs. Validate every selected non-null
field against its declared type before reducing it, even when a different
value determines `MIN` or `MAX`. An invalid field raises `E_PROVIDER`.
With no matching rows, `COUNT` is zero.
With no non-null observations, `DISTINCT` is zero and every numeric aggregate
returns null, including `SUM`. For three matching rows with a null field in
each, `COUNT` is 3, `DISTINCT` is 0 and `AVG` is null.

### Precision and rounding

The order of rows must not change a result. For an `INTEGER` result of `SUM`,
accumulate exactly and check the exact integer range on the final result.
For a mixed or binary64 sum, round the exact sum once to binary64.
For `AVG`, divide the exact sum by the number of observations before
rounding. For `STDDEV`, compute the exact population variance, round it
to binary64, then take its square root. One value gives zero. Round to
nearest, ties to even. Nonfinite results raise `E_NUMBER_OVERFLOW`.
For example, every permutation of `[1e16, 1.0, -1e16]` sums to 1.0.

For percentile `p`, sort ascending and interpolate linearly at the exact
zero-based index `(n - 1) * p / 100`. Round the interpolated value once
to binary64, ties to even. Median uses 50. The median of `[-1e308, 1e308]`
is `0.0`. For `[4503599627370496, 4503599627370497]`, the exact population
variance is `0.25` and `STDDEV` is `0.5`.

These rules apply to every provider. A database may compute a result only
when it guarantees the specified type, precision, rounding and empty-set
behavior. Otherwise use the Codel engine to compute it or reject the binding
with `E_BINDING`. No approximation or error tolerance is permitted.

### Row filters and templates

`where` accepts one predicate string or a flat, nonempty `all` list of
predicate strings. The left operand names a provider field. Nested JSON
access depends on the provider. Use `==`, `!=`, `>`, `>=`, `<`, `<=`, `in`
or `not in`. Aggregation also accepts `contains`, `not contains`, `starts_with`,
`ends_with` and `matches` where supported. For `contains` and `not contains`,
use a scalar operand on the right. The provider field on the left selects
substring search or array element comparison as in [membership](expression.md#membership). Reject nested groups, `any`, `not` and
compound predicate text.

Use a literal (including negative numbers) or a bare typed `facts.path`
on the right of a predicate. An aggregate or temporal fact operand may
end in a single [guarded index](expression.md#array-indices), including
when that equality supplies the dimension. Order comparisons require numbers.
Allow comparisons between `INTEGER` and `NUMBER` in either order. This
does not change the field type. For example, an integer price can be
compared with 1.5, but a stored price of 1.5 violates that declaration.
Check each reached filter operand against its declared field type.
Check the actual access key first, before testing equality. A non-null
key of the wrong type raises `E_TYPE` even when it would fail equality.
This includes a stored INTEGER outside the [exact range](context.md#numeric-values),
even if the comparison uses a NUMBER and conversion would round the key.
A null or absent key excludes the row without testing later filters.
A non-null field of the wrong type raises `E_TYPE` before any time
or aggregate checks. A row outside the chosen dimension or rejected
by an earlier filter does not reach later filters. Preserve that order
when pushing comparisons to a data source.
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

Use bare `facts.customer_id` to preserve the input type. A quoted
`"facts.customer_id"` is literal text. Reject missing or non-scalar
query keys. Interpolation does not build keys in `where`.

### Time windows

Omitting `window` selects all matching events strictly before `as_of`.
Otherwise select the half-open event-time interval `[start, end)`, including
the start and excluding the end. Standalone and grouped aggregates accept
the same forms.

| Shorthand | Expanded form | Meaning |
| --- | --- | --- |
| `window: 10min` | `window: {type: ROLLING, size: 10, unit: MINUTE}` | Previous 600 seconds |
| `window: 3mo` | `window: {type: ROLLING, size: 3, unit: MONTH}` | Same local time three months ago through the evaluation instant |
| `window: {calendar: 3mo}` | `window: {type: CALENDAR, size: 3, unit: MONTH}` | Current partial month and two preceding months |
| `window: {calendar: 3mo, include_current: false}` | `window: {type: CALENDAR, size: 3, unit: MONTH, include_current: false}` | Three completed months before the current month |

Use a positive integer and a case-sensitive suffix without spaces or leading
zeros. Expanded objects require integer `size` and `unit`. Omitted `type`
defaults to `ROLLING`. Only calendar windows allow boolean `include_current`
(default `true`). Normalize rolling windows to a string and calendar windows
to a mapping with `calendar` and explicit `include_current`. Reject mixed
forms, unknown keys, `last_` prefixes, `m`, `M` and string-valued `size`.

| Suffix | Unit | Rolling length | Calendar start |
| --- | --- | --- | --- |
| `s` | SECOND | 1 second | Unsupported |
| `min` | MINUTE | 60 seconds | Unsupported |
| `h` | HOUR | 3600 seconds | Unsupported |
| `d` | DAY | 24 hours | Midnight |
| `w` | WEEK | 7 days | Monday |
| `mo` | MONTH | 1 month | First of month |
| `q` | QUARTER | 3 months | January, April, July or October 1 |
| `y` | YEAR | 12 months | January 1 |

- Rolling windows end at `as_of`. Subtract the entire length once. For
  months, quarters and years preserve local time and clamp an invalid date
  to the target month's last day. March 31 minus one month falls on
  February 28 or 29. Use `30d` for exactly 720 hours.
- Calendar periods begin at local midnight. When including the current
  period, start `size - 1` periods before its beginning and end at `as_of`.
  Otherwise end at the current period's beginning and start `size` periods
  before that. At May 15, 2026 14:00 the three-month calendar examples
  above select March 1 through evaluation and February 1 through May 1
  (exclusive), respectively. A current period may be empty at its start.
- Use the server's local time zone and Gregorian calendar. No policy field
  sets the zone. A skipped local boundary advances by the gap. For a repeated
  boundary choose the earlier instant. A calendar day can span 23 or 25 hours.
- Validate fixed durations against signed 64-bit seconds. Calendar limits
  are 7,304,484 days or 1,043,497 weeks. Both forms allow at most 239,976
  months, 79,992 quarters or 19,998 years. Reject invalid windows before
  querying. If a boundary cannot be represented, fail with `E_AS_OF_UNAVAILABLE`.

For aggregation and temporal rows, an optional `available_at_field`
names the actual publication timestamp. If the source supplies a
publication field, use it even when the query omits `available_at`.
A query that explicitly selects a different field fails with `E_BINDING`.
For each event and publication field independently, require UTC Unix
seconds for `INTEGER` and a supported timestamp string for `STRING`.
A source may restrict publication to INTEGER seconds even when naming
a publication field is optional. Enforce that restriction during binding
whenever a field is selected. Without a declared type or restriction,
accept either representation. Exclude rows published after the evaluation
instant, even if the event occurred earlier. Missing or invalid publication
times on matching rows fail with `E_AS_OF_UNAVAILABLE`.

A row matches when it satisfies the entire business predicate, including
the dimension and every remaining filter. Discard nonmatches before
checking publication. Check publication before inspecting the event
timestamp or applying a window. A matching row with unknown publication
therefore fails even outside the window. A future publication skips the
event timestamp check. A visible matching row with a missing or invalid
event time raises `E_PROVIDER`. A binding that cannot compare the selected
time fields according to their declared types must fail with `E_BINDING`.
Apply this priority across the complete set of matching rows, independent
of scan order. A type error in a reached predicate takes priority over
time errors. Any invalid publication time takes priority over an invalid
visible event time. Both take priority over field validation and reduction.
Never decode an aggregate value from a row retained only to signal a time
error. Selecting an access key or pushing predicates to a data source must
preserve these results and errors.

The binding specifies deduplication,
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
A future timestamp in that snapshot may yield a negative result. Use the
same [event time](#event-time) as aggregates on the source.

Return an `INTEGER` for a match. Return null if the query succeeds and no
visible row matches. A matching row with a missing or invalid event time
raises `E_PROVIDER`. Propagate calculation errors and [query failures](#query-failures).

## Expression

Write a numeric expression directly. For example, given numeric `facts.amount`,

```yaml
feature:
  - id: total
    expression: "facts.amount * 2"
```

Omit `type` and `method` in new source. Normalization sets both to
`EXPRESSION`. During migration, accept the deprecated explicit
`type: EXPRESSION` with or without `method: EXPRESSION`. Emit a
`deprecated_expression_feature` warning and suggest removing both selectors
while keeping the expression and all metadata. An explicit `method` alone
is invalid. No removal version is specified. Other operators retain their
own method requirements.

No provider or window applies. Use the [expression tokens](expression.md#operator-precedence)
for numbers, identifiers and paths.

```text
formula = term { ("+" | "-") term }
term    = factor { ("*" | "/" | "%") factor }
factor  = number | "null" | ["feature."] identifier | "facts." path
        | "-" factor | "(" formula ")" | function "(" formula ["," formula] ")"
```

A literal `null` must be an operand of arithmetic or a numeric function.
Bare Feature IDs and `feature.<id>` create dependencies. `facts.path`
reads a numeric input. Only the [numeric functions](expression.md#numeric-functions)
are valid here. Their signatures, rounding and overflow rules apply to
all non-null operands. Reject other functions with `E_INVALID_REF` and
incorrect argument counts with `E_TYPE`.

Infer formula types in dependency order. Reject a known nonnumeric
reference even when another operand is always null. A dependency declared
only to control evaluation order need not be numeric.

Evaluate operands and arguments from left to right. Check every non-null
operand before propagating null. For example, if a Lookup returns a string
and a disabled Feature returns null, adding them fails with `E_TYPE`.
Reject the mismatch with `E_BINDING` before execution if the Catalog
declares that Lookup as `STRING`. Division or remainder by
zero produces null here. In ordinary expressions these operations raise
`E_DIVISION_BY_ZERO`. Missing inputs, type errors and nonfinite results
still fail. See [types and errors](expression.md#types-and-errors).

## Lookup

Lookup reads a precomputed value from the declared feature source. It accepts
no `when`, `window` or `as_of`. Each query sees the materialized state
available to it. Separate queries need not share a snapshot. A historical
read requires a suitable host snapshot or recorded observation.

### Lookup keys and fields

Supply one equality per key in the [Feature contract](contracts.md#feature).
Use a single predicate or a nonempty `all` list. Require a key name on the
left and a dotted fact path without indices or a non-null scalar literal on the right.
Reject indexed operands such as `id == facts.ids[0]` during Lookup
validation, even when the element is known to exist. Reject duplicate
keys, range tests and extra filters. Match operands by
name regardless of their order in `where.all`. For a composite key, supply
each component separately. Never join the values in the policy.
For a source with named fields, resolve an omitted field to the full
Feature ID. The same identifier selects the same field whether supplied
explicitly or by default. Apply the same Catalog membership and type
checks to both forms. Keep omission distinct for a scalar source, which
forbids an explicit field.

A storage provider's identifier length limit applies at binding time
to the selected physical field. It does not limit a Feature ID or a
logical field name during compilation. Never truncate the name. If the
provider cannot bind the selected field, fail with `E_BINDING` before
reading the source.

```yaml
feature:
  - id: credit_points
    from: borrower_profiles
    lookup:
      where: subject == facts.subject

  - id: risk_tier
    from: regional_profiles
    lookup:
      where:
        all:
          - subject == facts.subject
          - region == facts.region
      field: tier
```

The first query reads `credit_points`. The second reads `tier` and exposes
it as `feature.risk_tier`. The same query can read a row, a hash or a JSON
object with a declared `tier` field. For JSON, `{"tier":"A"}` returns `"A"`,
`{"tier":null}` returns null and `{}` means the field is missing. Reject
malformed JSON, a non-object document or a non-null member of the wrong
type with `E_BINDING`. A scalar source returns the entire stored value.
For example, the second query satisfies `keys: [region, subject]` even
though `subject` appears first in the query. A missing record or member
never triggers another query.

### Lookup results

| Condition | Result |
|---|---|
| Found non-null value | Return it unchanged, including `0`, `false` and `""`. |
| No row, missing key, missing member or a stored null | Return null. |
| Multiple matching rows, malformed response, invalid type or failed query | Fail evaluation. |

Preserve JSON types without interpolation. Bound each query by the provider
timeout. A provider cache may store found values, including null. Reuse
requires the same access scope, provider binding, result field and all
resolved query inputs, including their types. Cache expiration cannot change
a value already observed in this request.

Choose the business outcome in the Pipeline. This example uses the
`credit_points` Feature above and handles an absent score before comparison.

```yaml
pipeline:
  id: score_check
  decision:
    - when: feature.credit_points == null
      results: {outcome: HOLD}
    - when: feature.credit_points < 600
      results: {outcome: REVIEW}
    - default: true
      results: {outcome: PASS}
```

### Query failures

Propagate the original error immediately. This includes query errors
(`E_PROVIDER`), connection and transfer errors (`E_TRANSPORT`), timeouts
(`E_TIMEOUT`), missing historical evidence (`E_AS_OF_UNAVAILABLE`),
invalid bindings (`E_BINDING`), exhausted budgets (`E_EXECUTION_LIMIT`)
and type or parsing errors. A failed read produces no Feature value or
status. Stop evaluation before later dependencies, decisions and actions.
A successful miss requires evidence of absence when reading history.
[Service recovery](service.md#failure-handling) follows its own rules.
