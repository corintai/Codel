# Execution context

## Facts and results

The request is a JSON object whose top-level fields are declared by the
policy input schema. Bind it directly to immutable `facts`. The engine never
unwraps `event`, `input` or `facts`. These names have ordinary field semantics
if explicitly declared. No global field such as `event_type` or `operation`
is required. All calls see the same input. Reading it performs no lookup.
A Pipeline never redeclares inputs.

When accepting raw JSON, reject repeated object keys at any depth with
`E_INPUT_SCHEMA` before constructing the facts map. Compare decoded keys,
so `{"a":1,"\u0061":2}` is invalid. Hosts that pass a materialized map
must check uniqueness while decoding the original request.

For example, a request `{"action":"document.read"}` exposes `facts.action`
when the schema declares that field. A Registry may also route every valid
request to one Pipeline with `when: "true"`.

Supply a [request schema](schema/input.json) separately from the policy.
Each field key is its identifier. Objects are closed. Reject
undeclared fields, defaults, nulls, nonfinite numbers and type mismatches.
The maximum depth is 16 levels with at most 1024 fields. An optional object
may be absent. If present, validate all its children.

The contract requires a nonblank `name` and a `fields` map. Each field
requires `type` and Boolean `required`. The contract and fields accept
optional string descriptions. Use `BOOLEAN`, `STRING`, `INTEGER`, `NUMBER`,
`ARRAY` with a scalar `items` type, or `OBJECT` with nested `fields`.
Only arrays declare `items` and only objects declare nested `fields`.

Use the declared type to decode request numbers, including array items
and nested fields. For `INTEGER`, require the exact mathematical value of the JSON token to be integral and
within the [exact range](#numeric-values), including `100000`, `100000.0`
and `1e5`. Store it as an integer. Reject fractions and out-of-range values.
For `NUMBER`, use finite binary64. Normalize negative zero to zero.
An integer token (no decimal point or exponent) must fit the exact range
before conversion, even when it exceeds the host integer width. Check
the original digits and exponent before binary64 rounding. Reject
`99.9999999999999999` and `1e-999` for INTEGER even if they round to 100
and 0. Reject `18446744073709551616` for NUMBER. A syntactically valid
number outside the finite range, such as `1e400`, is an input error for
both numeric types. Preserve the original digits for validation even if
the decoder cannot represent the number. A host that supplies
already decoded values must enforce these checks during decoding. When
evaluating multiple requests, apply the checks to every request. When
comparing policies, check the original tokens against each input contract
independently. An intermediate contract that expects a STRING and rejects
an integer must still preserve the integer spelling for a subsequent
NUMBER check. A number accepted by one policy can be invalid for another.
For example, if one contract rejects a fractional integer field, another
may accept it as a NUMBER but reject a different field. Retain the digits
of both fields until each contract has checked the input. This includes
accepted requests and fields inherited from the original request. A
replacement field supplies its own digits and supersedes the entire
previous value, including any nested numbers. Check JSON syntax and key
uniqueness throughout the request before replacement. Check numeric
types on the effective fields after replacement. Reusing an intermediate
evaluation must preserve the same validation result as checking that
effective input directly, even after a rejection or a change of contract.
When selecting
declared fields, apply that selection recursively before validating the
selected data. An unselected number cannot invalidate its siblings.
Quoted numbers remain strings. These rules apply at the request boundary only. They do
not permit narrowing a computed number or changing the type of a policy
literal.

```yaml
name: "credit-request"
fields:
  amount_fen: {type: INTEGER, required: true}
  verified: {type: BOOLEAN, required: false}
  customer:
    type: OBJECT
    required: false
    fields:
      id: {type: STRING, required: true}
```

Validate the entire request before [Registry selection](registry.md).
Invalid input returns `E_INPUT_SCHEMA`. Prove availability on every path
to a read, including through optional parents. For example,
`all: [exists(facts.verified), facts.verified]` is safe. Presence includes
`false` and zero. A missing value read at runtime raises `E_MISSING_INPUT`.

Here `{"amount_fen": 0}` is valid. Adding `"customer": {}` fails input
validation because a present customer requires an ID. The condition
`all: [exists(facts.customer.id), facts.customer.id == "A"]` is safe in both
the absence and presence of the optional parent. An undeclared path
inside `exists` is still a compile error.

## Scalar arrays

Declare one scalar element type. This request contract accepts
`{"roles": ["reader", "admin"]}` and `{"roles": []}`.

```yaml
name: "access"
fields:
  roles: {type: ARRAY, items: STRING, required: true}
```

Validate every element before routing. Reject nulls, objects, nested
arrays and values outside the declared type or numeric range. Preserve
order and duplicates. A present empty array satisfies `exists`.
An optional array needs the same presence proof as any optional fact.

Use arrays in [array functions](expression.md#array-functions), [membership tests](expression.md#membership) such as
`facts.roles contains "admin"` and `facts.roles not contains "guest"`, [row filters](feature.md#row-filters-and-templates)
or [Service parameters](service.md#parameters) that accept JSON arrays.
Read individual items with zero-based [indices](expression.md#array-indices). Iteration and array equality are unsupported. Rule assignments,
decision fields and State values remain scalar.

## Numeric values

Scalars are `BOOLEAN`, `STRING`, finite binary64 `NUMBER` and exact `INTEGER` in the inclusive range
−9007199254740991 to 9007199254740991. Check every integer operation for
overflow. Division produces a number. To produce an integer from a number, use
[`ceil`, `floor`, `round` or `trunc`](expression.md#numeric-functions).
No implicit parsing or rounding applies.

The compiler checks numeric types. It cannot infer currencies from names
or detect mixed units. A temporal Feature's `unit` selects the elapsed-time
calculation only.

## Request variables

Each request starts with empty `vars`. All Pipelines share it. A writer
replaces exactly one top-level variable. A [Rule](rule.md#assigning-request-variables) or selected [Table row](table.md)
writes a scalar. A [Service](service.md#output-scope) can write a whole
response object or null on a recoverable failure. Nested paths are read-only. A write
replaces the previous value and invalidates all previous proofs about
its fields. Skips preserve the previous value and prove no fresh write.

Collect writer types across the entire policy, including call outputs
to `vars`, before checking any caller. A dynamic writer cannot erase a known
type constraint. A Rule or Table assignment consumes its value. Check
each dynamic value against the known writer type before evaluating the
next assignment. A mismatch raises `E_TYPE` and applies none of the
assignments. A NUMBER target also accepts an INTEGER. Merge known INTEGER
and NUMBER writers as NUMBER. Include types learned from the bound fields
of each caller, even across mutually exclusive Registry entries. Use the
same merged types to check reads and assignments at execution. Declaration
alone gives no guarantee of presence.
Reject unknown variables, incompatible known writer types and traversal
of a known scalar. For a typed response, check the first field against
its declared keys and use any [declared Service field types](service.md#typed-response-fields). For raw responses or unknown field types, check the
actual type at consumption. Traversing a non-object raises `E_TYPE`.
An absent result field raises `E_RESULT_UNAVAILABLE` on an ordinary read.

`exists(vars.stock)` proves only the root is present. For a dynamic
scalar child use `vars.stock.available != null` before reading it.
This [null comparison](expression.md#null-comparisons) requires a declared
variable and accepts an absent path. Use `exists(vars.stock.available)`
to distinguish a present null from a missing field. Test freshness
using the writer's guard or call result where applicable.

## Availability at a read

Track guarantees along evaluation paths. At a join, keep only guarantees
true on every path reaching that read. A condition can narrow the paths
again. A skipped operation supplies no new output values.

| Situation | What the reader can rely on |
|---|---|
| `all` | Later conditions run only after all earlier ones are true. |
| `any` | Later conditions run only after all earlier ones are false. |
| Matched Rule | Its `set` expressions see the pre-write values. The next Rule sees all committed writes. |
| Guarded call | Inside the call the guard holds. Afterward distinguish reached, skipped and completed [calls](pipeline.md#32-direct-call-results). |
| Shared callee | Check every caller. A guarantee from one call site alone cannot justify a read at another. |
| Selected table row | Earlier rows missed. This row's condition holds for its response expressions. |

For example, `all: [vars.limit != null, vars.limit > 0]` checks for a positive
limit even if the writer skipped. To require a new limit from a particular Rule, also prove that
the Rule completed, matched and assigned it. Recheck assumptions about
mutable values after intervening writes. A Router bypass cannot be
detected with `exists(results.check)`.

At minimum, recognize direct presence and completion tests, non-null
branches of direct variable comparisons, negation,
short-circuit implications and repeated identical immutable guards across
branches, including identical `all`, `any` and `not` groups.
For a guard formed by `all` or `&&`, recognize its immutable conjuncts
when all have been established on the current path, regardless of grouping,
order or additional terms. A literal `true` needs no further proof,
including in a single-element `all`. Reapply already established guards
to new writes after control flow rejoins, including Router, VETO Ruleset
and Table exits. Combine the conditions for reaching a step and matching
a Rule. A step guarded by `facts.a` that calls a Rule guarded by `facts.b`
establishes that Rule's writes under `facts.a && facts.b`. For example, if a Registry entry proves `facts.a` and a
called Rule writes `vars.x` under the same condition, the caller may read
`vars.x` after that call on this path.
A false `any` or `||` proves each alternative false, including under
negation and on the remaining path after a decision row misses. For
example, excluding A, B and C also excludes A and B. A true disjunction
does not identify the matching alternative. Conversely, establishing one
alternative proves the disjunction. After a multi-way join, exclude each
path independently. For example, a first Router arm that writes under
`facts.a` still establishes the write under `facts.a` after later
arms and the default rejoin it. The same rule applies to a first matching
Table row or terminating VETO rule. For a later arm, account for preceding
matches that would bypass the write. A default write requires all earlier
arms to miss. An intervening step that writes an unrelated variable
preserves these conditions. For example, if the first two arms test
`facts.a` and `facts.b`, and each writes `vars.x` under `facts.d`, then
`(facts.a || facts.b) && facts.d` suffices. Reversing the alternatives
or joining directly at the decision preserves this proof. If both writes
are unconditional, `facts.b || facts.a` alone suffices. When the default bypasses
the write, `facts.d` alone does not suffice.

A write guarded by `all: [facts.a, facts.b]`
can be read under `facts.b && facts.c && facts.a`. Neither `facts.a`
alone nor `facts.a && (facts.b || facts.c)` suffices. Never move a test
ahead of an earlier read to prove it safe. Keep runtime short-circuit order.
Calls over literals and immutable facts preserve guard immutability.
A call that reads `vars` cannot establish an immutable guard. Drop a proof when a write can change its subject. A variable
written on only one incoming path needs a fresh presence test unless
the current guard excludes all other paths. Where proof is unavailable,
report `E_INVALID_REF` at the read.

For a completed direct Rule call, a true `results.check.matched` proves
the presence of each root in that Rule's `set`. For a completed Table
call, `results.price.signal == "APPROVE"` proves only the writes shared
by **every** APPROVE row. Include the default when its signal matches,
and treat omitted signals as PASS. Check completion before using either
proof. A later overwrite preserves root presence but changes the value
and invalidates previous field guarantees.

## Evaluation scope

| Namespace | Lifetime and visibility |
|---|---|
| `facts` | Immutable for the request. The host declares and supplies application context as ordinary input fields. |
| `vars` | Shared across the request, including child calls. |
| `results` | Direct calls of this Pipeline invocation only. |
| `service`, `model`, `graph` | Outputs of this Pipeline invocation only, visible to its steps and the Rules and Tables they invoke. |
| `feature` | One observation per resource per request, shared across callers. |
| `state` | Shared request view of persistent records, including staged writes. |
| `list` | Membership operand. Each evaluated lookup follows the List binding and its cache policy. |

These are the complete expression namespaces. A Pipeline starts with empty
`results`, `service`, `model` and `graph`, including while evaluating its entry guard.
A Rule invoked directly or through a Ruleset reads the invoking Pipeline's
call outputs. A child Pipeline cannot inherit or overwrite those outputs.
Use `output: vars.stock` to share a response explicitly.

## Namespace naming

Decision data uses plural namespaces (`facts`, `vars`, `results`).
External references use the singular resource kind, as in
`feature.login_count` and `list.blocked_emails`. [Declaration keys](overall.md#document-and-resource-constraints)
are also singular. [Import groups](import.md#2-import-groups) are plural.

## Expression scope

| Context | Available references |
|---|---|
| Registry | Declared `facts` only. |
| Pipeline entry guard | Facts, available variables and external references except call outputs. |
| Rule condition or assignment, Table input or variable output | Entry guard scope plus available call outputs from the invoking Pipeline. |
| Ruleset conclusion | Facts, available variables and, only for a scored `ALL` invocation, `total_score`. |
| Pipeline step guard, State value, route, decision or response expression | Rule scope plus [local direct-call results](pipeline.md#32-direct-call-results). |
| Feature arithmetic | Numeric facts and [Feature dependencies](feature.md#expression). |
| Service and Model parameters | [Parameter bindings](service.md#parameters) only. |

Reading `service.<step_id>`, `service.<member_id>` or a configured output uses an existing value
without invoking a Service. A null comparison cannot prove that a call
ran. Check reachability first.

In expressions, `results.<step_id>` identifies a direct call by its local step ID.
A decision row's `results` defines the response. Its `set` cannot update
`vars`. See [static checks](overall.md#static-checks).

## External reads

[Model](model.md) and [Graph](graph.md) outputs use local step IDs.
[State](state.md) reads use declared resource IDs. Prove optional facts
present before resolving `key` or `start`. Each must be a string or integer
fact path. A call may use an earlier successful output in its parameters.

| Read | Type and availability |
|---|---|
| `model.<id>.<field>` | Declared scalar type after successful inference. |
| `state.<id>.found`, `state.<id>.value` | Boolean presence, then the declared scalar if present. |
| `graph.<id>.complete`, `graph.<id>.count` | Boolean coverage, then an integer if complete. |

Check IDs and field types even in unreachable operands. Prove availability
on every incoming path, including across guarded calls. For example,
`all: [results.authors.status == "COMPLETED", graph.authors.complete, graph.authors.count > 0]` is safe. `exists`
remains limited to facts and variables.

Evaluate Features and State on first use and reuse them across child calls. State reads also
see [staged writes](state.md#writes). Skipped operands cause no calls.
Missing bindings, invalid responses and provider errors stop evaluation.
Only a successful response can establish absence or incomplete coverage.
