# Matching a policy to external contracts

Use the input schema to type request facts. Resolve each external reference
by its [logical asset name](overall.md#external-capabilities) in the supplied
catalog. Check every required operation, including dependencies, conditional
steps, parallel members and actions on unselected decision rows. Local IDs
may differ from asset names. Never substitute an asset with a similar name.

Resolve the exact name in the group selected by the declaration. Use the
[external reference rules](overall.md#external-capabilities) even if an
entry with the same name would work in another group.

| Use | Catalog group | Evidence of permission |
|---|---|---|
| [Lookup](feature.md#lookup) | `feature_sources` | The entry declares `lookup`. |
| [Aggregation](feature.md#aggregation) | `feature_sources` | `aggregate` includes the requested method. |
| [Elapsed time](feature.md#temporal) | `feature_sources` | The entry declares `temporal`. |
| [List](list.md) membership | `lists` | `match_types` includes the selected mode. |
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

## Reading a catalog entry

Catalog v10 groups entries by role at the top level, alongside
`schema_version` and `revision`. A missing group, entry or operation
grants no access. Each group maps globally unique logical names to inline
signatures. Use the map key, including any dots, as the complete `from`
or `to` value. Never include the group name as a prefix. Only State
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
| Feature | Read `fields` or `value` on the entry. For lookup use `lookup.keys`. For `aggregate` use `methods`, `dimensions` and an optional `timestamp`. For `temporal` use `dimensions` and `timestamp`. |
| List | `key.type`, `match_types` |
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

Resolve named results using the [Feature defaults](feature.md#field-selection).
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
Use the published timestamp for a window or elapsed time, including when
the policy relies on the timestamp default. A source without a timestamp
cannot serve a window. Check the allowed methods. Numeric aggregates need a
numeric field. `DISTINCT` accepts any published scalar field. `COUNT` ignores
the field. A nullable column does not guarantee a result.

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
  Check the effective match mode, including the default `EXACT`.
  `PREFIX` and `REGEX` require string keys.
- Match the Graph start fact type, relation and target. Reject a hop
  count above the published maximum.
- Match the State key fact and declared value type against the store's
  allowed types. The policy chooses its own State ID. A write requires
  read access even on a path with no earlier read.

## Service and Model

Resolve each Service operation within its selected asset. Apply
[step overrides](service.md#operation-defaults) before checking required
names and argument types. Reject unknown arguments and calls marked
`read_only` unless the operation supports read-only use. Check the
published response names and types for field reads. When the policy
declares `response.fields`, match the entire published signature.
The [fallback rules](service.md#selective-fallback) still apply.

For a Model match every input name and the complete
output signature. Check input paths against facts, Feature results or
upstream Model fields. Deployment paths and model versions are outside the public signature.

## Action

Match the declaration's `params` against the single logical destination
selected by `to`. Include all required parameters. An optional destination
parameter can be omitted from the declaration. Once declared, it is
required on every [intent](action.md#decision-outputs). Reject unknown
parameters or incompatible types. Multiple subscribers share that
destination contract. The number of subscribers cannot change the number
of intents.
