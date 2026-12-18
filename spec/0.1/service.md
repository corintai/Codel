# Codel Service

## Service invocation in a Pipeline

Call a logical operation directly with `service: <asset>.<operation>`.
Split at the last dot. For example, `risk.records.credit` selects the
`credit` operation of the `risk.records` asset in the Catalog's `services`
group. Both names are static and case-sensitive. Follow the
[external contract](contracts.md#service-and-model).

A standalone [step](schema/language.json#/definitions/step) requires
`id`, `service` and `next`. Optional fields are `name`, `params`,
`when` and `output`. A [parallel member](pipeline.md#25-parallel-reads)
inherits the group guard and control flow. Only read-only operations can
run in parallel. Reject independent Service declarations, `import.services`,
a separate operation field, transport settings and policy fields
`read_only`, `response`, `fallback` and `on_error`.

### Parameters

Use [params](schema/common.json#/definitions/params) at the call site.
Each value accepts a JSON literal or a
[value expression](expression.md#value-expressions-and-interpolation).
`customer_id: ${facts.id}` preserves the ID type. `note: "Order ${facts.id}"`
produces text and `note: "facts.id"` sends a literal string. Literal arrays
and objects pass through without evaluating members. Reject parameter
objects with a top-level `expr` key.

Expressions may use available `facts`, `vars`, `service`, `model`, `graph` and `feature`
paths and literal array membership. Import referenced Features in the
Pipeline file. Evaluate parameters once in ascending ASCII name order.
Check arguments before dispatch. A skipped call evaluates no parameters.

### Output scope

Write the whole result to `service.<step_id>` by default. A standalone
step can replace this target with `output: service.<name>` or
`output: vars.<name>` using one identifier. Reject child paths as targets.
Only [request variables](context.md#request-variables) cross Pipeline
boundaries. Reads never invoke the provider.

| Event | `results.<step_id>.status` | Output |
|---|---|---|
| Valid successful response | `COMPLETED` | Logical response object |
| Operation timeout, unavailable connection, failed transfer or HTTP 5xx | `FAILED` | Replace the entire output with null and continue |
| Guard false | `SKIPPED` | Preserve any previous value |
| Router bypass | No entry | No write |

Model and Graph calls use the same statuses and failure rules with their own output namespaces. Service results have no `signal` or `matched`. Status always uses the
step ID, including after an output rename. Each parallel member has its
own status. A reached group is `SKIPPED` when its guard is false,
`FAILED` if any member failed, and `COMPLETED` if all succeeded.
Successful siblings keep their outputs.

### Failure handling

Recover only operation-level `E_TIMEOUT`, `E_TRANSPORT` and HTTP 500–599.
Record the failure reason when tracing is enabled. A failed call yields
no synthetic field values. An invalid binding, parameter error, HTTP 3xx
or 4xx (including authentication and authorization errors), invalid response,
malformed provider envelope or exhausted request budget stops evaluation.
Never treat a failed write-capable call as proof that no external effect occurred.

### Typed response fields

The operation's Catalog `response` defines its logical fields. The host
projects a successful reply and checks every declared field against its
non-null type. Missing or mistyped required fields fail with `E_PROVIDER`.
With a Catalog reject unknown fields even inside null tests. Without
a Catalog the host must enforce the contract and the engine checks
dynamic values at consumption.

Prove both availability and non-nullness before ordinary reads. A
[direct null comparison](expression.md#null-comparisons) of the reached
output or a field is safe on a failed call. A null root makes the field
compare equal to null. A positive `!= null` guard proves that path,
including on the remaining branch after an earlier `== null` decision.
A `COMPLETED` test proves all fields of the corresponding output until
it is overwritten. Group completion proves all member outputs. A presence
test alone cannot exclude null. Reject unguarded reads with `E_INVALID_REF`.
A Router bypass cannot be handled by checking an unreachable status.

### Call example

Given `catalog.stock` with a string parameter `item` and Boolean response
field `available`, a timeout selects `REVIEW`. A successful response with
`available: false` selects `DECLINE`.

```yaml
pipeline:
  id: reserve
  step:
    - id: check
      service: catalog.stock
      params: {item: "${facts.item}"}
      next: end
  decision:
    - when: service.check.available == null
      results: {outcome: REVIEW}
    - when: service.check.available
      results: {outcome: APPROVE}
    - default: true
      results: {outcome: DECLINE}
```

### Text inspection

For `document.inspect` the Catalog requires a string `text` and Boolean
fields `complete` and `matched`. The call status describes execution.
The `complete` field describes inspection coverage.

```yaml
pipeline:
  id: screen
  step:
    - id: scan
      service: document.inspect
      params: {text: "${facts.text}"}
      next: end
  decision:
    - when:
        any:
          - results.scan.status != "COMPLETED"
          - service.scan.complete == false
      results: {outcome: REVIEW}
    - when: service.scan.matched
      results: {outcome: DECLINE}
    - default: true
      results: {outcome: APPROVE}
```
