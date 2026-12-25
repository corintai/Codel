# Codel Action

A selected decision row produces ordered intents. Delivery happens
outside evaluation. An Action cannot be a step or affect its own decision.

## Declaration

Choose one form for each Action ID throughout a policy.

| Form | Where to define the contract |
|---|---|
| Return only, no parameters | Write `action: alert_supervisor` directly in the intent. |
| Return only, with parameters | Define a [typed Action](schema/language.json#/definitions/action) and import it when used across files. |
| Delivery requested | Put `to` on every intent and resolve its [Catalog parameters](contracts.md#action). |

Only typed return intents need an `action` declaration. Give each one
a unique `id` and a nonempty `params` map of required, non-null scalars.
Optional `name` and `description` are display metadata. Reject `to` on a
declaration, inconsistent destinations for one ID, bare strings and
provider settings. A local ID can never implicitly activate delivery.

## Decision outputs

Here `show_priority` is a typed response, `open_review` requests delivery
and `alert_supervisor` is a parameterless return intent. The destination
requires a string `customer` and an integer `priority`.

```yaml
action:
  - id: show_priority
    params: {priority: INTEGER}

pipeline:
  id: screen
  decision:
    - when: facts.score >= 80
      results:
        outcome: REVIEW
        actions:
          - action: open_review
            to: review_queue
            params:
              customer: "${facts.customer_id}"
              priority: 1
          - action: alert_supervisor
          - action: show_priority
            params: {priority: 1}
    - default: true
      results: {outcome: PASS}
```

Each [intent](schema/language.json#/definitions/actionIntent) has an
`action` ID unique in the row. An empty or absent map supplies no arguments.
Match the exact declared parameter keys for typed returns. Use
[direct imports](import.md#2-import-groups) across files. A child Pipeline
cannot emit actions. Select intents in the entry decision instead.

## Evaluation

Check all rows, including unreachable rows, using the same scope and
presence proofs as [response expressions](context.md#expression-scope).
Reject undeclared parameterized returns, missing direct imports and statically incompatible
types. Check dynamic values at evaluation. `NUMBER` also accepts integers.

Evaluate only the [selected row](pipeline.md#33-decision-rows-and-action-intents).
Evaluate `set` first, then intents in list order and arguments in ascending
ASCII key order. Check each computed argument against its parameter type
immediately. An invalid value raises `E_TYPE` before any expression or
external read for a later parameter. Use one pre-commit snapshot, including staged State.
A sibling output is never an input. Apply the [scalar value rules](expression.md#value-expressions-and-interpolation).
An expression or type error aborts before State commit. Release no partial
results or intents. A [failed or uncertain commit](state.md#commit-and-retries)
also withholds all intents.

Omit `to` from the result. Return each object with its ID and the supplied `params` replaced by
their evaluated values. For customer `"c7"` and score `80`, the list is

```json
[{"action":"open_review","params":{"customer":"c7","priority":1}},{"action":"alert_supervisor"},{"action":"show_priority","params":{"priority":1}}]
```

The result contains the selected intents in order, once each. Delivery to multiple destinations never duplicates an intent.

A score of 79 selects `PASS` and emits no intents.
