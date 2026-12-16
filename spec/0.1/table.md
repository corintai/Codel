# Codel Decision Table

Use a `table` for ordered comparisons over a fixed set of columns. Call it
from a [Pipeline](pipeline.md) with `{id: price, table: limits, next: end}`.
Declare one object per document. Use `import.tables` across files.

```yaml
table:
  id: limits
  columns: [facts.score, facts.income]
  rows:
    - conditions: [">= 750", ">= 20000"]
      signal: APPROVE
      set: {vars.limit: 500000}
    - conditions: [">= 700", "*"]
      signal: APPROVE
      set: {vars.limit: 100000}
    - default: true
      signal: REVIEW
      set: {vars.limit: 0}
```

## Structure

The [schema](schema/language.json#/definitions/table) requires `id`,
`columns` and `rows`. A nonblank `name` and a `description` are optional.

- List unique, dot-separated identifier paths in [Rule scope](context.md#expression-scope).
  Use at least one column. Every column must have a test in some row.
- Supply one or more conditional rows followed by exactly one `default: true`.
  Each conditional row has one string per column in `conditions`. The default
  has no conditions.
- A cell is `"*"` or a comparison operator (`==`, `!=`, `<`, `<=`, `>`, `>=`)
  followed by a scalar [expression literal](expression.md). For example,
  `"== \"GOLD\""` tests a string and `"!= null"` tests a nullable value.
  Reject expressions on the right, an all-wildcard row, or expanded tests
  totaling more than 1 MiB per table (UTF-8 bytes of path, space and cell).
- Each row must specify `signal`, `set` or both. Signals are `APPROVE`,
  `DECLINE`, `HOLD`, `REVIEW` or `PASS`. Omitting `signal` returns `PASS`.
  A `set` uses [Rule assignments](rule.md#assigning-request-variables).

## Evaluation

Visit rows in order. Test cells left to right using normal comparison and
null rules. A wildcard skips the read. A failed comparison skips the rest
of that row. An evaluation error propagates. Select the first matching row,
or the default if none match. Evaluate only its assignments against one
snapshot, then apply all writes together. An unconditional read after the
call requires a value on every reaching path.

The caller reads `results.price.status` and, after completion,
`results.price.signal`. The table contributes no score. Only the Pipeline
selects the decision. At score 750 and income 20000 both conditional rows
match, so the limit is 500000. At income 19999 the second row wins. Scores
below 700 reach the default.

## Calling the Table

Place this Registry and Pipeline alongside the Table above. Assume
required integer facts `score` and `income`. The decision returns the
selected limit only on approval.

```yaml
codel: "0.1"
registry:
  - when: "true"
    pipeline: pricing
pipeline:
  id: pricing
  steps:
    - {id: price, table: limits, next: end}
  decision:
    - when: results.price.signal == "APPROVE"
      results:
        outcome: APPROVE
        set: {limit: "${vars.limit}"}
    - default: true
      results: {outcome: REVIEW}
```
