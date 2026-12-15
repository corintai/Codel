# Codel State

State stores a typed value across requests. Use [`vars`](context.md#request-variables)
within a request and a [temporal Feature](feature.md#temporal) for elapsed time.
The host can bind an embedded store or a remote provider.

## Declaration

Use one `state` object. Required fields include a [resource ID](overall.md#document-and-resource-constraints)
unique within this kind and a nonblank `provider` binding name.
`description` is an optional string. For cross-file references use
[`import.states`](import.md#2-import-groups) in each referring file.

```yaml
state:
  id: strikes
  provider: moderation_store
  key: facts.author_id
  value_type: integer
```

A [State definition](schema/external.json#/definitions/state) also requires
`key` and `value_type`. The key references a string or
integer fact. The value type is `boolean`, `integer`, `number` or `string`.
Records are scoped by host, provider, State ID and typed key. Integer `42`
and string `"42"` are distinct.

## Reads

The first access, including a first `set` with no prior read, obtains
the current revision or confirms absence. For a write, evaluate its guard
and value first, then acquire the baseline if still unknown. A skipped
write performs no such read. Preserve the original baseline across all
subsequent writes and child calls. A failed observation aborts the request.
Missing keys yield `found: false`. Zero, `false` and empty strings are present. A failed read, null or type mismatch stops evaluation.

Require proof of presence before reading `value`. Use a guard such as
`state.strikes.found && state.strikes.value >= 3` or a preceding write
on every incoming path.

## Writes

Use an explicit [Pipeline step](pipeline.md#2-supported-steps). The
following fragment increments the counter for a completed Rule hit.

```yaml
step:
  id: record_flag
  name: "Count a flagged submission"
  type: state
  state: strikes
  operation: increment
  value: 1
  when: results.flagged_submission.status == "completed" && results.flagged_submission.matched
  next: clear_flags
```

| `operation` | Effect |
|---|---|
| `set` | Create or replace the value with the declared scalar type. |
| `increment` | Add a signed integer delta to an integer State. Start at zero on confirmed absence. Check [integer bounds](context.md#numeric-values) after each addition. |

Evaluate `value` once in step scope using the [value rules](expression.md#value-expressions-and-interpolation).
For `increment` use an integer literal or a whole integer expression
such as `value: ${facts.delta}`. Interpolation produces text and is
valid only for `set` on a string State.
Reject known incompatible types at compile time and check dynamic values before staging. A false guard skips the step.
Stage writes in order. Later reads across parent and child Pipelines see
the latest staged value and `found: true`. Only State steps can write State.

### Updating an existing policy

A State step requires `id`, `name`, `type: state`, `state` (resource
ID), `operation`, `value` and `next`. Only `when` is optional.
This [next step](../../examples/agent-governance/knowledge-ingestion/pipelines/ingest.yaml)
resets the counter for a completed miss.

```yaml
step:
  id: clear_flags
  name: "Reset the counter after a clean submission"
  type: state
  state: strikes
  operation: set
  value: 0
  when: results.flagged_submission.status == "completed" && !results.flagged_submission.matched
  next: end
```

| Start | Rule observation | Value visible to the decision |
|---|---|---|
| Absent | Match | 1 |
| 2 | Match | 3 |
| 2 | Miss | 0, with `found: true` |
| 2 | Skipped | 2, with neither write staged |

Reject `increment` with `value: 0.5`, `results.record_flag.status` and
a Rule target of `state.strikes.value`. Changing the State ID, provider
or typed key changes which stored record is addressed. Plan any required
data migration separately.

## Commit and retries

- **Engine** — Stage writes until the entry decision and its response
  expressions succeed. Commit before returning any outcome, including
  `decline`. Discard staged writes on evaluation failure.
- **State provider** — Atomically apply the staged values only if each
  written key still matches its observed revision or absence. On conflict,
  apply none and return `E_STATE_CONFLICT`.
- **Host** — Configure storage and tenant isolation. Manage request IDs,
  duplicate delivery and retries. Resolve uncertain commits before retrying.

A request may read multiple providers. If executed writes target more than
one provider, fail before submitting any writes. Skip commit when no writes
ran. On commit failure or uncertainty, the engine withholds the decision
and intents without retrying. Earlier Service calls cannot be rolled back.

The [example](../../examples/agent-governance/knowledge-ingestion/pipelines/ingest.yaml)
increments on a flag, resets on a clean submission and preserves the
counter when inspection is incomplete.
