# Matching a policy to external contracts

Use the input schema to type request facts. Resolve each external reference
by its [logical asset name](overall.md#external-capabilities) in the supplied
Resource Catalog. Check every required operation, including dependencies, conditional
steps, parallel members and actions on unselected decision rows. Local IDs
may differ from asset names. Never substitute an asset with a similar name.

Resolve the exact name in the group selected by the declaration. Use the
[external reference rules](overall.md#external-capabilities) even if an
entry with the same name would work in another group.

| Use | Resource Catalog group | Evidence of permission |
|---|---|---|
| [Lookup](feature.md#lookup) | `feature_sources` | The entry declares `lookup`. |
| [Aggregation](feature.md#aggregation) | `feature_sources` | `aggregate` includes the requested method. |
| [Elapsed time](feature.md#temporal) | `feature_sources` | The entry declares `temporal`. |
| [List](list.md) membership | `lists` | The key type matches and `match_type` fixes the mode. |
| [Service](service.md) step | `services` | `operations` includes the selected operation. |
| [Model](model.md) prediction | `models` | The model and its input and output signatures are present. |
| [Graph](graph.md) traversal | `graphs` | The traversal matches the published relation, target and hop limit. |
| [State](state.md) read | `state_stores` | `capabilities` includes `read`. |
| State `SET` or `INCREMENT` | `state_stores` | `capabilities` includes both `read` and `write`. |
| [Action](action.md) with `to` | `destinations` | The destination and its parameter signature are present. |

A disabled Feature, local expression or Action without `to` needs no
capability of its own. Check the members of a [Feature group](feature.md#feature-groups)
individually against the shared source.

Every published asset requires a complete contract. Reject a missing
contract, a mismatched type or an incompatible use with
[`E_BINDING`](errors.md). Check an unknown value at
execution when it becomes available. Accept an `INTEGER` input where
`NUMBER` is required. Preserve all other input types without coercion.
Descriptions explain business meaning and units. They never supply names,
types, defaults or permissions.

## Policy and host checks

The host validates the Catalog format, revision and binding configuration
before supplying the logical contracts. Reject incompatible combinations
of operations and visibility settings with `E_BINDING` before publishing
a Catalog. Every advertised operation must support those settings. Policy validation uses the published
names, capabilities, signatures, constraints and types below. No connection
details or credentials are needed to check a policy against a Catalog.
Without a Catalog, check all types known from the policy and input schema.
Defer only checks that require unavailable contracts or dynamic values.

A signature describes the type of a present value. A parameter marked
`required: false` may be omitted. This flag does not permit an explicit
null. Apply each operation's absence rules separately, including
[Lookup misses](feature.md#lookup-results), [empty aggregates](feature.md#aggregate-result-types)
and [call failures](service.md#output-scope). A nullable result still has
to match its declared type whenever present.

## Reading a Resource Catalog entry

Resource Catalog v12 groups entries by role at the top level, alongside
`schema_version` and `revision`. A missing group, entry or operation
grants no access. Each group maps globally unique logical names to inline
signatures. Use the map key, including any dots, as the complete `from`
or `to` value, List suffix, Model or Graph selector, or as the asset portion of a Service selector. Never include the group name as a prefix. Only State
stores carry an explicit `capabilities` list. A field's `type` describes
its value. Resource entries have no `id`, `type` or `contract` wrapper.

This catalog excerpt allows a lookup and a State read.

```yaml
feature_sources:
  credit.profiles:
    fields:
      subject: {type: STRING, description: "Borrower identifier"}
      credit_points: {type: INTEGER, description: "Credit score in points"}
    lookup: {keys: [subject]}
state_stores:
  attempts:
    description: "Attempt counters by subject"
    key_types: [STRING]
    value_types: [INTEGER]
    capabilities: [read]
```

Use `from: credit.profiles` for the lookup. Reject an aggregate from
that source or a write to a State bound to `attempts`.

| Contract | Fields to match |
|---|---|
| Feature | Read `fields` or `value` on the entry. For lookup use `lookup.keys`. For `aggregate` use `methods` and `dimensions`. For `temporal` use `dimensions`. Both require the same source-level `timestamp`. |
| List | `key.type`, `match_type` |
| Graph | `start.type`, `relation`, `target`, `max_hops` |
| State | `key_types`, `value_types` |
| Service | `operations.<id>.params` and `operations.<id>.response`. Check `read_only` on the entry's corresponding operation. |
| Model | `inputs`, `outputs` |
| Action | `params` |

Parameter and result maps associate names with typed fields. A Service or
Action parameter is required unless marked `required: false`. Use an
empty parameter map for an operation or destination with no parameters.

## Feature

Read the result shape alongside the permitted queries in `feature_sources`.
The entry must provide exactly one of `fields` and `value`. Each field
or value declares a scalar type (`STRING`, `INTEGER`, `NUMBER` or `BOOLEAN`).
Only the ordered `keys` list belongs inside `lookup`.

| Entry | Lookup keys | Result |
|---|---|---|
| `fields` without `format` | Each key names a declared field. Match its type. | One declared field from the matching row. |
| `value` without `format` | String keys | The entire scalar. Reject an explicit `field`. |
| `fields` with `format: hash` | String keys | One named hash member. |
| `fields` with `format: json` | String keys | One top-level member of a JSON object. |

Resolve named results using the [Lookup field rules](feature.md#lookup-keys-and-fields).
The field must exist in the entry. Reject a nested path, an undeclared
member or any other format. A string-key source supports lookup only.
Its keys identify the record independently of the named result fields.

Match `lookup.where` against the exact set of distinct `lookup.keys`.
For string keys, require a nonempty string per component. With multiple keys
reject `:` in any component, including in a literal. Check names and types
before execution and validate resolved values before reading the store.
Join the values with `:` in declared key order. Use a single value as supplied.

For an aggregate or temporal query, choose one allowed dimension and
match its type. Check every referenced column and comparison operand.
Published fields are scalar. Reject a nested path through one of these
fields. Compare signed numeric literals by their numeric type just like
positive literals. For a string `subject`, both `subject == -1` and
`subject.foo == "x"` fail with `E_BINDING`.
Read `feature_sources.<name>.timestamp` for [event time](feature.md#event-time).
It names one `INTEGER` or `STRING` field in `fields`. Reject a missing,
unknown or incompatible field with `E_BINDING`. A lookup-only source
omits `timestamp`. For a source that publishes `available_at`, use the
[publication rules](feature.md#time-windows) for both live and offline
rows. Check that any publication field named by the query or source
is an `INTEGER` or `STRING` field. For example, both operations below use `placed_at`
even if the order was updated later.

```yaml
feature_sources:
  orders:
    timestamp: placed_at
    fields:
      customer_id: {type: STRING}
      placed_at: {type: INTEGER}
      updated_at: {type: INTEGER}
    aggregate: {dimensions: [customer_id], methods: [COUNT]}
    temporal: {dimensions: [customer_id]}
```

Check the allowed methods. Numeric aggregates need a
numeric field. `DISTINCT` accepts any published scalar field. `COUNT` ignores
the field. Infer the [aggregate result type](feature.md#aggregate-result-types)
from the method and declared field type. Check [precision and rounding](feature.md#precision-and-rounding)
before delegating calculations. A nullable column does not guarantee a result.

For example, assume a source named `credit.profiles` supports only
`lookup` with key `subject: STRING` and result column
`credit_points: INTEGER`. Given a required string fact `subject`, the
following declaration returns the score.

```yaml
feature:
  - id: points
    from: credit.profiles
    lookup:
      where: subject == facts.subject
      field: credit_points
```

Reject an extra key, a missing `subject`, an integer subject or a request
for an aggregate. Omitting `field` would select the undeclared column `points`.

## List, Graph and State

- Check the left operand of `in` and `not in` against the List key type.
  Use the published `match_type`. `PREFIX` and `REGEX` require string keys.
- Match the Graph start fact type and enforce `max_hops`. The asset
  already selects the edge relation and target predicate.
- Match the State key fact and [explicit or inferred type](state.md#declaration)
  against the store. The policy chooses its own State ID. A write requires
  read access even on a path with no earlier read.

## Service and Model

Resolve `service: borrower_records.credit` directly against
`services.borrower_records.operations.credit`. Check required parameter
names and types at each call site. Reject unknown parameters. Require
Catalog `read_only: true` for every parallel member. Match field reads
against the published response. Apply [Service output and failure rules](service.md#output-scope)
even when deployment checks are deferred to the host.

For each `model` step match every argument name and type to `inputs`.
Type each field read using `outputs`. Validate the entire
[logical prediction](model.md#reading-a-prediction) after projection.
Deployment paths and model versions are outside the public signature.

## Action

Resolve an [intent](action.md#decision-outputs) with `to` against a single
destination. Check every supplied value against `params`. Allow omission
only for `required: false`. Reject unknown parameters. Several subscribers
share the destination contract and receive projections of the same intent.
Typed returns without `to` use the local declaration.
