# Codel State

State stores a typed value by key across requests. A policy can read that
value and stage changes for later requests. A [Feature](feature.md)
can read an external observation. Only a State step can stage a change
to a State record.

Check the [external contract](contracts.md#list-graph-and-state) when a catalog is supplied.

## Declaration

Use a nonempty `state` sequence. Each item requires a [resource ID](overall.md#document-and-resource-constraints)
unique within this kind. The required [`from`](overall.md#external-capabilities) selects an entry in `state_stores`.
Optional fields are a nonblank `name` and a string `description`. For cross-file references use
[`import.states`](import.md#2-import-groups) in each referring file.

```yaml
state:
  - id: strikes
    from: strikes
    key: facts.author_id
```

A [State definition](schema/external.json#/definitions/state) requires `key`.
When the store exposes one `value_types` entry, infer `value_type`
from it. For example, the declaration above needs no type for a store
restricted to integers. If several types are available require an explicit
`value_type`. An explicit type must belong to the store. Without a Catalog,
defer inference and compatibility checks to the binding host. The key references a string or
integer fact. The value type is `BOOLEAN`, `INTEGER`, `NUMBER` or `STRING`.
Records are scoped by host, provider, State ID and typed key. Integer `42`
and string `"42"` are distinct.

## Reads

The first access, including a first `SET` with no prior read, obtains
the current revision or confirms absence. For a write, evaluate its guard
and value first, then acquire the baseline if still unknown. A skipped
write performs no such read. Preserve the original baseline across all
subsequent writes and child calls. A failed observation aborts the request.
Missing keys yield `found: false`. Zero, `false` and empty strings are present. A failed read, null or type mismatch stops evaluation.

Require proof of presence before reading `value`. Use a guard such as
`all: [state.strikes.found, state.strikes.value >= 3]` or a preceding write
on every incoming path.

## Writes

Use an explicit [Pipeline step](pipeline.md#2-supported-steps). After the
[guarded Rule call](rule.md#guarded-rule-call), increment the counter
only when `inspect` completes with a match.

```yaml
- id: record_flag
  name: "Count a flagged submission"
  state: strikes
  operation: INCREMENT
  value: 1
  when:
    all:
      - results.inspect.status == "COMPLETED"
      - results.inspect.matched
  next: clear_flags
```

| `operation` | Effect |
|---|---|
| `SET` | Create or replace the value with the declared scalar type. |
| `INCREMENT` | Add a signed integer delta to an integer State. Start at zero on confirmed absence. Check [integer bounds](context.md#numeric-values) after each addition. |

Evaluate `value` once in step scope using the [value rules](expression.md#value-expressions-and-interpolation).
For `INCREMENT` use an integer literal or a whole integer expression
such as `value: ${facts.delta}`. Interpolation produces text and is
valid only for `SET` on a string State.
Reject known incompatible types at compile time and check dynamic values before staging. A false guard skips the step.
Stage writes in order. Later reads across parent and child Pipelines see
the latest staged value and `found: true`.

### Guarded writes

A State step requires `id`, `state` (resource ID), `operation`, `value` and
`next`. Both `name` and `when` are optional.
The next step resets the counter for a completed miss.

```yaml
- id: clear_flags
  name: "Reset the counter after a clean submission"
  state: strikes
  operation: SET
  value: 0
  when:
    all:
      - results.inspect.status == "COMPLETED"
      - not:
          - results.inspect.matched
  next: end
```

| Start | Rule observation | Value visible to the decision |
|---|---|---|
| Absent | Match | 1 |
| 2 | Match | 3 |
| 2 | Miss | 0, with `found: true` |
| 2 | Skipped | 2, with neither write staged |

Reject `INCREMENT` with `value: 0.5`, `results.record_flag.status` and
a Rule target of `state.strikes.value`. Changing the State ID, provider
or typed key changes which stored record is addressed.

## Commit and retries

All five [outcomes](overall.md#signals-and-outcomes) represent completed
decisions. Use this decision after `clear_flags` to read the staged count.

```yaml
decision:
  - when: results.inspect.status == "SKIPPED"
    results: {outcome: REVIEW}
  - when:
      all:
        - state.strikes.found
        - state.strikes.value >= 3
    results: {outcome: DECLINE}
  - when:
      all:
        - results.inspect.status == "COMPLETED"
        - not:
            - results.inspect.matched
    results: {outcome: APPROVE}
  - default: true
    results: {outcome: REVIEW}
```

On a third consecutive match the count rises from two to three. The
engine commits the new count before returning `DECLINE`. An incomplete
inspection skips both writes and returns `REVIEW` without reading the count.

The engine waits until the entry decision and its response expressions
succeed. It skips commit if no writes ran. A request can read from
multiple providers, but all staged writes must target one provider.
That provider applies the writes atomically only if every written key
still matches its observed revision or absence. This check covers only
written keys. It does not validate read-only keys or Feature observations.
The commit excludes external [Service](service.md) calls and
[Action](action.md) delivery. A later delivery failure leaves the committed
values in place.

| Case | Effect on State | What the caller receives |
|---|---|---|
| `APPROVE`, `DECLINE`, `REVIEW`, `HOLD` or `PASS` with a successful commit | All staged writes take effect. | The decision and any action intents. |
| Evaluation fails before commit | The engine discards staged writes. | The evaluation error. |
| Writes target multiple providers | The engine submits no writes. | `E_STATE_COMMIT`. |
| A written key no longer matches its observed revision or absence | The provider applies none of the writes. | `E_STATE_CONFLICT`. |
| The provider confirms that the commit failed for another reason | No writes take effect. | `E_STATE_COMMIT`. |
| The commit outcome is unknown, for example after a timeout | The writes may have taken effect. | `E_STATE_COMMIT` with an unknown outcome. |

On failure the engine withholds the decision and action intents. It never
retries the commit or rolls back earlier Service calls. An
[unknown commit outcome](errors.md#execution) gives no guarantee that
the stored values are unchanged. A new evaluation may apply the same
increment again. State provides no automatic request deduplication,
expiry or deletion. A `SET` to zero leaves a present record.
