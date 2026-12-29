# Policy examples by task

Start with the [authoring tutorial](policy-authoring.md) for a complete policy.
Use these patterns to change one part of an existing policy.

## Choosing a value

Follow the [string rules](../../spec/0.1/overall.md#writing-strings).
Quote punctuation that YAML treats as syntax. For example, write
`name: "Batch #1"` to keep the number. In a table, write
`- [">= 700", "*", APPROVE]`. Check changes with `codel fmt --check`.

Write a condition directly, for example `when: facts.amount > 100`.
Use `${...}` to compute a value. Suppose the request carries integer
`amount` equal to 120.

```yaml
set:
  vars.amount: ${facts.amount}
  vars.limit: "${facts.amount * 3}"
  vars.message: "Amount: ${facts.amount}"
```

The first two assignments store integers 120 and 360. The third stores
the string `"Amount: 120"`. A bare `facts.amount` in a value field would
store the path as text. To display the literal text `${facts.amount}`,
write `"$${facts.amount}"`.

For a multiline message, use a [YAML block](../../spec/0.1/overall.md#writing-strings).
This example keeps the line break between the two lines and omits the
final newline. Change `|-` to `|` to keep it.

```yaml
set:
  vars.message: |-
    Your request is under review.
    Amount: ${facts.amount}
```

In a flow mapping, quote the expression as in
`set: {vars.amount: "${facts.amount}"}`. YAML quoting preserves the
expression's result type. The [same value rules](../../spec/0.1/expression.md#value-expressions-and-interpolation)
apply to Service parameters, State writes and returned fields. A field
that requires a path, such as a State key, still takes `facts.id` directly.

The [payment example](../../examples/policies/fraud/pipelines/prepare-payment.yaml)
guards a Service step with `when`. A skipped step leaves the previous
output untouched. Store the whole response at `vars.review_note` and use
`vars.review_note.text != null` to check that the field is present
and non-null. The application binds the Service address and credentials.

Write each [step](../../spec/0.1/pipeline.md#2-supported-steps) directly in
`pipeline.step`. For example, `- {id: check, rule: large_batch, next: end}` calls the
Rule and then evaluates the Pipeline decision. Add a display `name` if it
helps explain the call. Keep the reserved target `end` lowercase.

The compiler starts at the only step with no incoming edges. Follow
`next` to trace the flow, even if steps appear in a different file order.
For a [branch](../../examples/policies/fraud/pipelines/payment.yaml),
put `next` on each route and finish with `- {default: true, next: risk_check}`.
Use distinct step IDs when calling the same resource twice. Each call has
its own `results.<step_id>` entry if reached.

For a [decision without steps](../../examples/policies/fraud/pipelines/unhandled.yaml)
omit `step`. Use a final default even for a single outcome.

## Choosing a built-in function

Use the [function reference](../../spec/0.1/expression.md#built-in-functions)
to check the argument and result types. For example, a five-cent amount
split in two gives `2.5`. Choose `floor` for a two-cent upper bound or
`round` for a three-cent nearest share. Decide where any remaining cent
goes before writing a budget or emitting an Action.

The [delegation example](../../examples/policies/agent-governance/rules/untrusted-chain.yaml)
rejects empty requests and checks every requested permission against
the verified parent grant. For `["read", "delete"]` and `["read"]`,
`intersects` succeeds but `subset` fails. Use `intersects` to detect
a shared risk signal. Use `subset` to check a whole grant.

For [text screening](../../examples/policies/agent-governance/pipelines/prompt-injection.yaml),
test `length(trim(facts.text)) > 0` before calling the scanner. Pass the
original text to the scanner. For an optional field, put `exists(facts.text)`
first in the same `all` group.

### Migrating existing expressions

- Replace helper Rules that only cap a value with `min` or `max` at the
  point of use. Keep a separate Rule if its hit, reason or score matters.
- Review numeric Feature outputs. `ceil`, `floor` and `round` now produce
  exact integers and fail on overflow. Mixed `min` and `max` calls return
  a number regardless of the selected operand. Verify downstream types
  and update replay baselines when those representations change.
- The delegation example now takes `parent_permissions` and
  `requested_permissions` instead of a precomputed `scope_subset` flag.
  Derive the parent array from verified grants for the same resource.
  Supply exact permission IDs. Wildcards have no special meaning.

## Working with optional data

Suppose a request can carry a list of roles. Add a field to the request
schema's `fields` map.

```yaml
roles:
  type: ARRAY
  items: STRING
  required: false
```

Put the field first to avoid quoting the entire YAML condition.

```yaml
when:
  all:
    - exists(facts.roles)
    - facts.roles contains "admin"
    - facts.roles not contains "suspended"
```

An omitted field skips both checks. An empty array is present and has no
matches. A numeric element fails request validation. For a string array,
`"administrator"` does not match the element `"admin"`. A string field such
as `facts.email contains "@example.org"` uses substring matching.

Use `facts.country in ["US", "CA"]` for a fixed set and
`facts.subject not in list.blocked_accounts` for a named List. Feature filters keep
the provider column first, as in `status in facts.statuses`.

When a Rule may skip a write, test the variable directly. For example,
`all: [vars.limit != null, vars.limit > 0]` skips the numeric check if the
limit is absent or null. A zero limit reaches the numeric check.
Use `exists(vars.limit)` if an explicit null counts as present.
See [null comparisons](../../spec/0.1/expression.md#null-comparisons).

For an external value, decide what a successful null result means. The
[payment example](../../examples/policies/fraud/pipelines/prepare-payment.yaml) tests
`feature.average_payment_1h == null` and omits the average when no value
is available. It returns the count even when the count is zero. The host
can then distinguish an absent average from a measured zero.

To explain a decision, follow the [engine trace](../sdk/engine.md#trace-and-replay)
to the selected row. Keep customer-facing codes under `results.reasons`
with `visibility: PUBLIC`. A hit in a Rule never publishes a reason by itself.
If execution failed, start with the [diagnostic code](../../spec/0.1/errors.md).

## Express a threshold matrix

Use a [decision table](../../spec/0.1/table.md) when several thresholds use
the same inputs. Here both facts are required integers. Put specific cases
first. Check the boundary at 750 and incomes immediately below and above 20000.

```yaml
table:
  id: limits
  inputs: [facts.score, facts.income]
  outputs: [signal, vars.limit]
  rows:
    - [">= 750", ">= 20000", APPROVE, 500000]
    - [">= 650", ">= 10000", APPROVE, 100000]
  default:
    signal: REVIEW
    vars.limit: 0
```

Read each row from left to right in header order. If a review should
leave a previous limit unchanged, omit `vars.limit` from `default`. In a
conditional row, use `[">= 600", "*", REVIEW, {skip: true}]` to keep that
column in place. Writing `0` would replace the limit. See
[partial assignments](../../spec/0.1/table.md#output-cells-and-partial-assignments).

Call it with `- {id: price, table: limits, next: end}`. Check
`results.price.signal == "APPROVE"` in the Pipeline decision and return
`set: {limit: "${vars.limit}"}` on approval. If the data comes from two
independent GETs, use the [parallel example](../../tests/policies/parallel-table/registry.yaml)
and [its table](../../tests/policies/parallel-table/limits.yaml). Keep a
dependent request in a later step. Verify that skipped groups make no calls
and reversed completion order produces the same decision.

The first matching row wins. A Ruleset in `ALL` mode evaluates every Rule.
Keep scoring in the Ruleset. Test compound conditions explicitly and review a
[historical diff](../cli/backtesting.md#compare-historical-records-offline)
before deploying a change.

## Handle missing Feature values

When migrating a Feature, remove `fallback`. Decide what a successful
miss means in the Pipeline. For example, route `feature.score == null` to
`HOLD` before comparing the score with a threshold. A score of zero can
then follow the normal scoring rules. The same pattern handles an empty
Temporal history. A failed read stops execution before any business
decision. See [Lookup results](../../spec/0.1/feature.md#lookup-results).

For a calculated value, write `{id: total, expression: "facts.amount * 2"}`.
The compiler warns about older explicit EXPRESSION declarations. Keep
the formula, ID and metadata and remove `type` and `method`. Leave
`aggregate.method` and `temporal.method` in place.

Check the [aggregate return type](../../spec/0.1/feature.md#aggregate-result-types)
before passing a result to an Action or State. For example, the minimum
of integer amounts can populate an INTEGER parameter. Their average
requires NUMBER even when it equals a whole number.

## Share the source for related Features

Suppose a Rule checks recent declines and another uses all attempts for
the last hour. Start with a standalone Feature if only one count is needed.

Use singular declaration keys and plural import groups. For example,
`import.features` loads files containing `feature` and `feature_group`.
Each group has its own `feature` list. Cross-file State and typed return
contracts use `import.states` and `import.actions`. List, Model, Graph
and Service references need no import.

When migrating older policies, move a Feature's `feature_key` into `id`.
Preserve its separate display name and description. Keep any former opaque
system ID in upstream metadata. For Features without a `feature_key`
and Feature groups, move the former reference `name` into `id`. Existing
expressions and selectors keep using the same identifier. Confirm that
group IDs are unique across imports.

```yaml
feature:
  - id: declines_10m
    from: card_attempts
    name: "Declines in ten minutes"
    aggregate:
      method: COUNT
      where:
        all:
          - subject == facts.subject
          - status == "declined"
      window: 10min
```

Check `feature_sources.card_attempts.timestamp` in the Catalog to see
which column counts as [event time](../../spec/0.1/feature.md#event-time).
If the table has several time columns, the provider selects one in `resources.yaml`.

To add the second count, replace that declaration with a group. Move the
shared row selection into `source`. Keep
the decline filter on its member so successful attempts still count toward
the hourly total.

```yaml
feature_group:
  - id: card_velocity
    from: card_attempts

    source:
      where: subject == facts.subject

    feature:
      - id: declines_10m
        aggregate:
          method: COUNT
          where: status == "declined"
          window: 10min

      - id: attempts_1h
        aggregate:
          method: COUNT
          window: 1h
```

Keep `feature.declines_10m` in the existing Rule. Read the new counter as
`feature.attempts_1h`. If both declarations live in `history.yaml`, add
`import: {features: [history.yaml]}` to the caller. Define `facts.subject`
in the input contract and bind `card_postgres` in the host. With one decline
five minutes ago and one success twenty minutes ago, expect counts of
one and two. Check a different subject too.

Run `codel format --policy ./policy` on the complete policy. It formats the
Registry, imported resources and input schema. It leaves the resource configuration unchanged.
It separates sections, resource declarations, steps and decision rows
with a blank line. It keeps each call and its parameters together.

In a Ruleset, put `mode` immediately after `name`, or after `id` when the
Ruleset has no name. This lets readers see how the Ruleset evaluates its Rules
before reading the list. See [payment risk](../../examples/policies/fraud/rulesets/payment-risk.yaml)
and [price offer](../../examples/policies/risk/rulesets/price-offer.yaml).
The formatter applies this order and expands `ruleset.rules` in evaluation
order, one ID per line. Use `codel fmt --policy ./policy --check` in CI to
check the same layout without writing files.

See [Feature groups](../../spec/0.1/feature.md#feature-groups) and the
[online payment example](../../examples/policies/fraud/features/payment.yaml)
for a shared filter and an expression that reads two group members.

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-19 | Collect worked examples for expressions, tables and Features. |
