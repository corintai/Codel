# Codel specification

[`versions.json`](versions.json) is the source of truth for language
versions. Each key in `versions` matches a directory under `spec/` and
the exact string in the Registry document's `codel` field. Each policy
declares the language once. All other resources inherit it through the
[resolution context](0.1/import.md#4-resolution).

| Manifest field | Meaning |
|---|---|
| `versions[version].status` | `released` identifies a supported specification. `draft` identifies a proposal under review. |
| `latest_supported` | The latest supported version. It must refer to a `released` entry, or be `null` when no release is supported. |
| `retired` | Previously published language IDs reserved permanently. Never use one for a new language revision. Retired IDs have no supported directory. |
| `unlisted_status` | `deprecated`. Any version absent from `versions` is unsupported, even if a directory remains. |

Language 0.2 was published before the current 0.1. A Registry declaring
`"0.2"` requires migration, including resource and input contracts.
Reject it with [`E_INVALID_VERSION`](0.1/errors.md#source-and-compilation).
Do not retry it under another language or change only its declaration.

## Codel 0.1

[Specification](0.1/overall.md) · [Rule index](0.1/rules.md) · [Acceptance cases](0.1/overall.md#acceptance-cases)

The [minimal policy](0.1/overall.md#minimal-policy) illustrates a single
source file and a separate input schema. For references across source
files, see [import resolution](0.1/import.md#4-resolution).

| Question | Reference |
|---|---|
| How does a request enter a policy? | [Registry](0.1/registry.md), [Pipeline](0.1/pipeline.md) |
| Which conditions run and how do they combine? | [Rule](0.1/rule.md), [Ruleset](0.1/ruleset.md), [Decision Table](0.1/table.md), [Expressions](0.1/expression.md) |
| Where are inputs, variables and decisions visible? | [Context](0.1/context.md), [Decision results](0.1/overall.md#decision-results) |
| Which Resource Catalog entries and signatures does a policy require? | [External contracts](0.1/contracts.md) |
| How can a decision request follow-up work? | [Action](0.1/action.md) |
| How do files form a complete policy? | [Imports](0.1/import.md) |
| How do I diagnose a failure? | [Errors](0.1/errors.md) |
| How does the policy compute features, query lists or call services? | [Feature](0.1/feature.md), [List](0.1/list.md), [Service](0.1/service.md) |
| How does the policy use predictions and inspect text? | [Model](0.1/model.md), [Service](0.1/service.md#text-inspection) |
| How does the policy share state or query relationships? | [State](0.1/state.md), [Graph](0.1/graph.md) |

## Schemas

Choose the [schema for the document being validated](0.1/overall.md#schemas).
The Registry selects the schema directory. For a resource in isolation,
use the [standalone validation rules](0.1/overall.md#language-version).
Schema filenames are local to the version directory.

## Validation boundaries

| Check | Examples |
|---|---|
| YAML source | Duplicate keys, file headers, [YAML scalar and collection rules](0.1/overall.md#yaml-source). |
| Decoded document | Paired `codel` and `registry` fields, types, permitted step selectors, presence of a default row. |
| [Resolved policy](0.1/overall.md#static-checks) | One Registry, inherited language version, direct imports, valid expressions, availability of values, exactly one default in final position. |
| [Execution](0.1/overall.md#evaluation-conformance) | Input validation, order of effects, provider calls, failures and observable results. |
