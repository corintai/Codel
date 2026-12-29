# Codel Decision Table

Use a `table` for ordered comparisons over a fixed set of columns. Call it
from a [Pipeline](pipeline.md) with `{id: price, table: limits, next: end}`.
Declare one object per document. Use `import.tables` across files.

```yaml
table:
  id: limits
  inputs: [facts.score, facts.income]
  outputs: [signal, vars.limit]
  rows:
    - [">= 750", ">= 20000", APPROVE, 500000]
    - [">= 700", "*", APPROVE, 100000]
  default:
    signal: REVIEW
    vars.limit: 0
```

## Structure

The [schema](schema/language.json#/definitions/table) requires `id`,
`inputs`, `outputs`, `rows` and `default`. A nonblank `name` and a
`description` are optional.

- `inputs` lists one or more unique paths in [Rule scope](context.md#expression-scope).
  Use dotted identifiers only. Array indices are invalid here.
  Each path must be tested in at least one row.
- `outputs` lists one or more unique targets. Each is `signal` or
  `vars.<identifier>`. An input may also be an output.
- `rows` is a nonempty matrix. Each row contains the input cells in
  declaration order followed by the output cells in declaration order.
  The width is exactly the number of inputs plus the number of outputs.
- `default` is a separate nonempty mapping. It can supply a `signal`
  even when the matrix has no signal column. Each variable key must
  appear in `outputs`. Omit variables that should keep their previous state.

### Input cells

Use `"*"` to skip a read, or a comparison operator (`==`, `!=`, `<`, `<=`,
`>`, `>=`) followed by a scalar [expression literal](expression.md).
For example, `"== \"GOLD\""` tests a string and `"!= null"` tests a nullable
value. Reject expressions on the right and rows with only wildcards as inputs.
The expansion budget is 1 MiB per table (`E_IMPORT_LIMIT`). Count the UTF-8 bytes of each
expanded test (path, space and cell) and each variable target copied into
a matrix row. Wildcards and skipped writes cost zero.

### Output cells and partial assignments

A signal cell requires `APPROVE`, `DECLINE`, `HOLD`, `REVIEW` or `PASS`.
If a row has no signal column or the default omits its signal, that
result returns `PASS`. Use explicit `PASS` in a declared signal column.

A variable cell takes a [Rule assignment value](rule.md#assigning-request-variables)
or exactly `{skip: true}`. A skip leaves an existing value unchanged and an
absent variable absent. A literal `null` is invalid. The string `"*"` in an
output cell writes text. Every row must supply a signal or at least one
assignment. Short rows and rows that skip every output are invalid.

```yaml
table:
  id: adjustment
  inputs: [facts.score]
  outputs: [signal, vars.limit, vars.grade]
  rows:
    - [">= 750", APPROVE, 500000, A]
    - [">= 700", APPROVE, "${facts.income * 3}", {skip: true}]
  default:
    signal: REVIEW
```

For a required integer score of 710, the second row writes only the
limit. Given required integer income, it uses three times that income.
An `APPROVE` guard proves the limit was written on both matching paths.
It gives no such guarantee for the grade. See [variable availability](context.md#request-variables).

## Evaluation

Visit rows in order. Test cells left to right using normal comparison and
null rules. A wildcard skips the read. A failed comparison skips the rest
of that row. An evaluation error propagates. Select the first matching row,
or the default if none match. Evaluate only its assignments against one
snapshot, then apply all writes together. An unconditional read after the
call requires a value on every reaching path.

The caller reads `results.price.status` and, after completion,
`results.price.signal`. The table contributes no score. Only the Pipeline
selects the decision. In the `limits` example, at score 750 and income 20000 both conditional rows
match, so the limit is 500000. At income 19999 the second row wins. Scores
below 700 reach the default.

## Calling the Table

Place this Registry and Pipeline alongside the `limits` Table. Assume
required integer facts `score` and `income`. The decision returns the
selected limit only on approval.

```yaml
codel: "0.1"
registry:
  - when: "true"
    pipeline: pricing
pipeline:
  id: pricing
  step:
    - {id: price, table: limits, next: end}
  decision:
    - when: results.price.signal == "APPROVE"
      results:
        outcome: APPROVE
        set: {limit: "${vars.limit}"}
    - default: true
      results: {outcome: REVIEW}
```
