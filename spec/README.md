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
| `unlisted_status` | `deprecated`. Any version absent from `versions` is unsupported, even if a directory remains. |

Select draft versions by filtering entries with `status: "draft"`.
To release a draft, update its status and `latest_supported` in the manifest.
To retire a version, remove its entry and update `latest_supported` if needed.
Policy files and directory names stay the same when status changes.

## Codel 0.1

[Specification](0.1/overall.md) · [Acceptance cases](0.1/overall.md#acceptance-cases)

To [write or edit a policy](../docs/guides/policy-authoring.md), start with
the [single-file example](0.1/overall.md#minimal-policy) and its separate
input schema. See [splitting a policy](0.1/import.md#moving-a-rule-to-a-new-file)
for the equivalent file layout.

| Question | Reference |
|---|---|
| How does a request enter a policy? | [Registry](0.1/registry.md), [Pipeline](0.1/pipeline.md) |
| Which conditions run and how do they combine? | [Rule](0.1/rule.md), [Ruleset](0.1/ruleset.md), [Decision Table](0.1/table.md), [Expressions](0.1/expression.md) |
| Where are inputs, variables and decisions visible? | [Context](0.1/context.md), [Decision results](0.1/overall.md#decision-results) |
| How do files form a complete policy? | [Imports](0.1/import.md) |
| How do I diagnose a failure? | [Errors](0.1/errors.md) |
| How does the policy compute features, query lists or call services? | [Feature](0.1/feature.md), [List](0.1/list.md), [Service](0.1/service.md) |
| How does the policy use predictions and inspect text? | [Model](0.1/model.md), [Content](0.1/content.md) |
| How does the policy share state or query relationships? | [State](0.1/state.md), [Graph](0.1/graph.md) |

## Schemas

Choose the [schema for the document being validated](0.1/overall.md#schemas).
The Registry selects the schema directory. For a resource in isolation,
use the [standalone validation rules](0.1/overall.md#versions-and-release-criteria).
Schema filenames are local to the version directory.

## Validation boundaries

| Check | Examples |
|---|---|
| YAML source | Duplicate keys, file headers, [YAML scalar and collection rules](0.1/overall.md#yaml-source). |
| Decoded document | Paired `codel` and `registry` fields, types, permitted step selectors, presence of a default row. |
| [Resolved policy](0.1/overall.md#static-checks) | One Registry, inherited language version, direct imports, valid expressions, availability of values, exactly one default in final position. |
| [Execution](0.1/overall.md#release-conformance) | Input validation, order of effects, provider calls, failures and observable results. |
