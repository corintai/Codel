# Codel Service

A Service exposes named operations to Pipeline steps. The host resolves each
operation within the [entry selected by `from`](overall.md#external-capabilities) in `services`. The policy defines inputs, expected results
and recovery behavior. Transport settings are invalid in the policy.

Check the [external contract](contracts.md#service-and-model) when a catalog is supplied.

## Declaration

Use a nonempty `service` sequence. Each [Service](schema/external.json#/definitions/service)
requires an `id` unique across Services, a static `from` and a nonempty `operation` sequence.
Import declarations in other files through `import.services`.

### Operation fields

An [operation](schema/external.json#/definitions/operation) requires a local
`id` unique within its Service. Both the Service and each operation may
include a nonblank `name` and a string `description`.

| Optional field | Meaning |
|---|---|
| `params` | [Default inputs](#operation-defaults) overridden by step parameters. |
| `read_only` | Defaults to false. Require a read-only host operation when true. Parallel members must set this on their operation. |
| `response.fields` | Nonempty map of output names to scalar types. |
| `response.fallback` | [Recovery value or selective fallback](#selective-fallback). |

Reject `provider`, `method`, `path`, `timeout_ms`, `query_params`,
`request_body` and `response.mapping`. The host resolves routing and
converts a successful response to the logical result before field checks.

### Typed response fields

Each field has type `STRING`, `BOOLEAN`, `INTEGER` or `NUMBER`. A typed
response must be an object containing a compatible non-null value for each
declared field. Keep only those fields. Missing or mistyped fields count
as `INVALID_RESPONSE`. A non-null fallback must supply exactly the declared
keys with compatible values. Without `fields`, the result can be any JSON
value and field access is checked at execution.

### Text inspection

The following Service requires two Boolean fields. The Pipeline passes
`facts.text` as JSON data and reads both fields from a single response.

```yaml
service:
  - id: document
    from: document
    operation:
      - id: inspect
        response:
          fields:
            complete: BOOLEAN
            matched: BOOLEAN

pipeline:
  id: screen
  name: Screen a document

  step:
    - id: scan
      service: document.inspect
      params:
        text: "${facts.text}"
      next: end

  decision:
    - when:
        not:
          - service.scan.complete
      results:
        outcome: REVIEW

    - when: service.scan.matched
      results:
        outcome: DECLINE

    - default: true
      results:
        outcome: APPROVE
```

Both fields are required in this example. The policy decides how to handle
an incomplete inspection. Service fields have no cross-field access guards.

## Service invocation in a Pipeline

A standalone step requires `id`, `service: <service_id>.<operation_id>`
and `next`. Resolve both case-sensitive IDs. Reject a bare ID or a separate
`operation` field. Optional fields are `name`, `params`, `when` and `output`.
A false guard follows `next` without resolving parameters, calling the
operation or writing an output. A [parallel member](pipeline.md#25-parallel-reads)
uses the same selector and inherits the group's control flow.

### Output scope

A successful call replaces one whole output at `service.<step_id>` or
the specified `output`. Explicit targets are exactly `service.<name>` or
`vars.<name>` with one identifier. Never assign through a child path.
Read nested responses using dot paths such as `vars.stock.available`.

Each Pipeline invocation starts with empty `service` outputs. Only
[`vars`](context.md#request-variables) crosses calls. A bypass or skip
preserves earlier writes. Prove a write on every path to an ordinary
read. A [direct null comparison](expression.md#null-comparisons) on
a declared `vars` path also handles an absent output. Reuse
the same immutable guard when reading a conditional output. Reading
never invokes the operation. A missing output raises `E_RESULT_UNAVAILABLE`.

For typed responses reject unknown fields at compile time. After a
conditional overwrite or branch join, an unguarded read must be valid for
every possible response. A matching immutable guard can identify the writer.
An absent raw field raises `E_RESULT_UNAVAILABLE` on an ordinary read.

### Operation defaults

Operation defaults and step parameters share the [same form](schema/common.json#/definitions/params).
Use an identifier for each parameter name. Each value accepts a JSON
literal or a [value expression](expression.md#value-expressions-and-interpolation).
`customer_id: ${facts.id}` preserves the ID type. `note: "Order ${facts.id}"`
produces text and `note: "facts.id"` sends the literal path. A whole
expression may supply an array, object or null when supported by the operation. Literal arrays and objects pass through without evaluating
members. Reject parameter objects with a top-level `expr` key.

Expressions may use available `facts`, `vars`, `service` and `feature`
paths and literal array membership. The declaring file imports each
referenced Feature. Resolve all references and syntax even for overridden
defaults. Check the effective expressions for type and availability
at every use in the caller's Pipeline scope, under the step guard.
An unused default cannot require a particular caller's local output.
Reject unknown namespaces, forbidden references and intrinsically invalid
expressions such as `${1 + true}` even in overridden defaults.

Merge by name with step values taking precedence. Evaluate only the
winning parameters, once each in ascending ASCII name order. A missing
path or invalid type fails before sending. See the
[operation schema](schema/external.json#/definitions/operation).

## Call example

```yaml
service:
  - id: catalog
    from: catalog
    operation:
      - id: stock
        read_only: true
        params: {warehouse: west}
        response:
          fields: {available: BOOLEAN}
          fallback: {on: [TIMEOUT], value: {available: false}}
pipeline:
  id: reserve
  step:
    - id: check
      service: catalog.stock
      params: {item: "${facts.item}", warehouse: east}
      next: end
  decision:
    - when: service.check.available
      results: {outcome: APPROVE}
    - default: true
      results: {outcome: REVIEW}
```

For `facts.item` equal to `"A/42"` the operation receives
`{"item":"A/42","warehouse":"east"}`. A timeout supplies `available: false`
and selects `REVIEW`. An unavailable connection fails this example.

### Selective fallback

An absent or null fallback disables recovery. A plain non-null value covers
`SERVICE_ERROR` and `INVALID_RESPONSE`. An object containing `on` must
contain only `on` and `value`. Supply a nonempty list of distinct categories
and a non-null value. Use this form to return a literal object containing `on`.

| Category | Condition |
|---|---|
| `TIMEOUT` | The operation exceeds its own deadline (`E_TIMEOUT`). |
| `UNAVAILABLE` | A connection or transfer fails (`E_TRANSPORT`). |
| `SERVICE_ERROR` | The external operation reports an unsuccessful response. |
| `INVALID_RESPONSE` | Missing result or failed field validation. |

Propagate unselected errors. A fallback cannot hide a binding error,
a missing input, a malformed host envelope or exhaustion of a request budget.
