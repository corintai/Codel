# Execution context

## Facts and results

Bind the validated request directly to immutable `facts`. The payload has
no `facts` wrapper. All calls see the same input. Reading it performs no
lookup. A Pipeline never redeclares inputs.

Supply a [request schema](schema/input.json) separately from the policy.
At each level the field name must match its key. Objects are closed. Reject
undeclared fields, defaults, nulls, nonfinite numbers and type mismatches.
The maximum depth is 16 levels with at most 1024 fields. An optional object
may be absent. If present, validate all its children.

The schema requires a nonblank `name` and a `fields` map. Each entry
requires `name`, `field_type` and Boolean `required`. Schema and field
descriptions are optional strings. Use `boolean`, `string`, `integer`, `number`,
a [scalar array](#scalar-arrays) or a nested `object.schema` with the same
structure. Field keys are identifiers.

```yaml
name: credit-request
fields:
  amount_fen: {name: amount_fen, field_type: integer, unit: CNY_fen, required: true}
  verified: {name: verified, field_type: boolean, required: false}
  customer:
    name: customer
    required: false
    field_type:
      object:
        schema:
          name: customer
          fields:
            id: {name: id, field_type: string, required: true}
```

Validate the entire request before [Registry selection](registry.md).
Invalid input returns `E_INPUT_SCHEMA`. Prove availability on every path
to a read, including through optional parents. For example,
`exists(facts.verified) && facts.verified` is safe. Presence includes
`false` and zero. A missing value read at runtime raises `E_MISSING_INPUT`.

Here `{"amount_fen": 0}` is valid. Adding `"customer": {}` fails input
validation because a present customer requires an ID. The expression
`exists(facts.customer.id) && facts.customer.id == "A"` is safe in both
the absence and presence of the optional parent. An undeclared path
inside `exists` is still a compile error.

## Scalar arrays

Declare one scalar element type. This request contract accepts
`{"roles": ["reader", "admin"]}` and `{"roles": []}`.

```yaml
name: access
fields:
  roles:
    name: roles
    field_type: {array: {item_type: string}}
    required: true
```

Validate every element before routing. Reject nulls, objects, nested
arrays and values outside the declared type or numeric range. Preserve
order and duplicates. A present empty array satisfies `exists`.
An optional array needs the same presence proof as any optional fact.

Use arrays in [membership](expression.md#membership), [row filters](feature.md#row-filters-and-templates)
or [Service parameters](service.md#operation-defaults) that accept JSON arrays.
There is no indexing, iteration or array equality. Rule assignments,
decision fields and State values remain scalar.

## Numeric values

Only numeric fields may declare a nonblank `unit`.
Scalars are `boolean`, `string`, finite binary64 `number` and exact `integer` in the inclusive range
−9007199254740991 to 9007199254740991. Check every integer operation for
overflow. Division produces a number. Narrowing a number to integer requires
an explicit conversion outside Codel 0.2. No implicit parsing or rounding.

Use integer minor units with a currency-specific unit such as `CNY_fen` and
integer basis points for rates. Unit names compare exactly. Assigning a fact value to
`vars` preserves its unit. Copies, sums, differences and comparisons must
preserve compatible units. Multiplication by a unitless factor preserves
the original unit. Reject unspecified conversions and mixed currencies.
Perform decimal conversion and rate rounding at a declared business boundary
before supplying an exact result.

In comparisons, addition, subtraction and remainder, a numeric literal
paired with a quantity takes that quantity's unit. Remainder preserves
the dividend's unit. Thus
`facts.amount_fen >= 100` compares against 100 fen. A literal used
as a multiplier is unitless. Do not infer units from field names or
relabel a variable to reconcile incompatible units. Division by a
nonzero unitless factor preserves the numerator's unit. Dividing two
quantities with the same unit yields a unitless ratio. Products or
quotients that require an undeclared compound unit need a value
computed outside the policy.

## Request variables

Start each request with empty `vars`. A [Rule assignment](rule.md#assigning-request-variables)
writes a scalar. Infer its type from all writers and reject conflicting
types and names with no writer. A [Service output](service.md#service-invocation-in-a-pipeline)
may also store mapped data at an explicit path. Check each value used in
an expression against the required operand type.

All calls, including children, share committed variable writes. Later writes replace
earlier values at the same path. Skipping a call leaves earlier values
intact. Use `exists(vars.limit)` to test presence
and check call completion when a fresh computation matters.

## Availability at a read

Track guarantees along evaluation paths. At a join, keep only guarantees
true on every path reaching that read. A condition can narrow the paths
again. A skipped operation supplies no new output values.

| Situation | What the reader can rely on |
|---|---|
| `a && b` or `all` | Later conditions run only after all earlier ones are true. |
| `a` OR `b` or `any` | Later conditions run only after all earlier ones are false. |
| Matched Rule | Its `set` expressions see the pre-write values. The next Rule sees all committed writes. |
| Guarded call | Inside the call the guard holds. Afterward distinguish reached, skipped and completed [calls](pipeline.md#32-direct-call-results). |
| Shared callee | Check every caller. A guarantee from one call site alone cannot justify a read at another. |
| Selected table row | Earlier rows missed. This row's condition holds for its response expressions. |

For example, `exists(vars.limit) && vars.limit > 0` tests any available
limit. To require a new limit from a particular Rule, also prove that
the Rule completed, matched and assigned it. Recheck assumptions about
mutable values after intervening writes. A Router bypass cannot be
detected with `exists(results.check)`.

## Evaluation scope

| Namespace | Lifetime and visibility |
|---|---|
| `facts` | Immutable for the request. The host declares and supplies application context as ordinary input fields. |
| `vars` | Shared across the request, including child calls. |
| `results` | Direct calls of this Pipeline invocation only. |
| `service` | Outputs of this Pipeline invocation only, visible to its steps and the Rules they invoke. |
| `feature`, `model`, `graph`, `content` | One observation per resource per request, shared across callers. |
| `state` | Shared request view of persistent records, including staged writes. |
| `list` | Membership operand. Each evaluated lookup follows the List binding and its cache policy. |

These are the complete expression namespaces. Keep credentials and
connector configuration outside the policy. A Pipeline starts with empty
`results` and `service`, including while evaluating its entry guard.
A Rule invoked directly or through a Ruleset reads the invoking Pipeline's
Service outputs. A child Pipeline cannot inherit or overwrite those outputs.
Use `output: vars.stock` to share a response explicitly.

## Namespace naming

Decision data uses plural namespaces (`facts`, `vars`, `results`).
External references use the singular resource kind, as in
`feature.login_count` and `list.blocked_emails`. Collection keys and
[import groups](import.md#2-import-groups) remain plural.

## Expression scope

| Context | Available references |
|---|---|
| Registry | Declared `facts` only. |
| Pipeline entry guard | Facts, available variables and external references except Service outputs. |
| Rule condition or assignment | Entry guard scope plus available Service outputs from the invoking Pipeline. |
| Ruleset conclusion | Facts, available variables and, only for a scored `all` invocation, `total_score`. |
| Pipeline step guard, State value, route, decision or response expression | Rule scope plus [local direct-call results](pipeline.md#32-direct-call-results). |
| Feature arithmetic | Numeric facts and [Feature dependencies](feature.md#expression). |
| Service parameters | [Parameter bindings](service.md#operation-defaults) only. |

Reading `service.<step_id>` or a configured output uses an existing value
without invoking a Service. A null comparison cannot prove that a call
ran. Check reachability first.

In expressions, `results.<id>` refers to a direct call in the current Pipeline.
A decision row's `results` defines the response. Its `set` cannot update
`vars`. See [static checks](overall.md#static-checks).

## External reads

[Model](model.md), [State](state.md), [Graph](graph.md) and [Content](content.md)
each use a single object under the corresponding lowercase resource key.
Use an [ID](overall.md#document-and-resource-constraints) unique within
that kind and a nonblank `provider` naming a host binding. An optional
`description` has no effect. Use direct [imports](import.md#2-import-groups)
for cross-file references.

Read `<kind>.<id>.<field>` in Rules and Pipeline expressions, including
State step values. These paths are unavailable in the Registry, Ruleset
conclusions, Feature expressions and Service parameter bindings. A
resource's request paths must name declared scalar `facts`. Prove optional
paths present before each access. No request path can refer to a variable,
a call result or another provider.

| Read | Type and availability |
|---|---|
| `model.<id>.<field>` | Declared scalar type after successful inference. |
| `state.<id>.found`, `state.<id>.value` | Boolean presence, then the declared scalar if present. |
| `graph.<id>.complete`, `graph.<id>.count` | Boolean coverage, then an integer if complete. |
| `content.<id>.complete`, `content.<id>.matched` | Boolean coverage, then a Boolean finding if complete. |

Check IDs and field types even in unreachable operands. Prove availability
on every incoming path, including across guarded calls. For example,
`content.document.complete && content.document.matched` is safe. `exists`
remains limited to facts and variables.

Evaluate on first use, once per request and resource ID within its kind.
Reuse the observation across branches and child calls. State reads also
see [staged writes](state.md#writes). Skipped operands cause no calls.
Missing bindings, invalid responses and provider errors stop evaluation.
Only a successful response can establish absence or incomplete coverage.
