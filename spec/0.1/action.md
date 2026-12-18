# Codel Action

An Action declares a typed output. A selected decision row produces an
ordered list of intents. The policy cannot invoke an Action as a step or
observe its delivery. Delivery has no effect on the outcome.

## Declaration

Use a nonempty `action` sequence. Each [declaration](schema/language.json#/definitions/action)
requires an [ID](overall.md#document-and-resource-constraints) unique among
Actions. Optional `name` is nonblank display text and `description` is a
string. The optional `params` map uses identifier keys and scalar types
`BOOLEAN`, `INTEGER`, `NUMBER` or `STRING`. Every declared parameter is
required and non-null. Omit `params` for no arguments.

An optional [`to`](overall.md#external-capabilities) names one logical
destination in the `destinations` group. Match its [parameter contract](contracts.md#action). The host can deliver to multiple subscribers in order.
Omitting `to` makes this a return-only intent. Reject `to` on intents
and `provider` on both declarations and intents. Selection and argument evaluation
are independent of delivery configuration.

```yaml
action:
  - id: open_review
    to: review_queue
    params:
      customer: STRING
      priority: INTEGER
  - id: alert_supervisor
  - id: show_review_banner
```

## Decision outputs

Use the declarations above in the same file, or directly import their
file through [`import.actions`](import.md#2-import-groups). Assume a required
string `facts.customer_id` and a required integer `facts.score`.

```yaml
pipeline:
  id: screen
  decision:
    - when: facts.score >= 80
      results:
        outcome: REVIEW
        actions:
          - action: open_review
            params:
              customer: "${facts.customer_id}"
              priority: 1
          - action: alert_supervisor
    - default: true
      results: {outcome: PASS}
```

Each [intent](schema/language.json#/definitions/actionIntent) names one
Action by ID. Match the declared parameter keys exactly. An omitted map
and an empty map both supply no arguments. Each ID may appear only once
per row, even with different arguments. Reject bare string intents.
A Pipeline used as a child cannot declare nonempty `actions`. Put the
intents on the entry decision and use the child signal in its conditions.

## Evaluation

Check all rows, including unreachable rows, using the same scope and
presence proofs as [response expressions](context.md#expression-scope).
Reject unknown IDs, missing direct imports and statically incompatible
types. Check dynamic values at evaluation. `NUMBER` also accepts integers.

Evaluate only the [selected row](pipeline.md#33-decision-rows-and-action-intents).
Evaluate `set` first, then intents in list order and arguments in ascending
ASCII key order. Use one pre-commit snapshot, including staged State.
A sibling output is never an input. Apply the [scalar value rules](expression.md#value-expressions-and-interpolation).
An expression or type error aborts before State commit. Release no partial
results or intents. A [failed or uncertain commit](state.md#commit-and-retries)
also withholds all intents.

Return each object with its ID and the supplied `params` replaced by
their evaluated values. For customer `"c7"` and score `80`, the list is

```json
[{"action":"open_review","params":{"customer":"c7","priority":1}},{"action":"alert_supervisor"}]
```

The result contains the selected intents in order, once each. Delivery to multiple destinations never duplicates an intent.

A score of 79 selects `PASS` and emits no intents.
