# Codel imports

## 1. Source structure

The entry file contains one Registry. Declare `codel: "0.1"` once, in the
same YAML document as `registry`. All other documents and files in the
resolved policy inherit this version, including transitive dependencies.
Scope the selection to this resolution. A shared file may be used by
independent Registries and must satisfy each one's language rules.

Only the first document of a file may declare `import`. It can contain
resources or serve as a separate [import header](schema/import-header.json)
containing only `import`, followed by `---` and resource documents.
Imports apply to the whole file. Reject empty documents, duplicate keys,
a second import declaration or a header without resources. Hash the
original bytes.

Check each [source document](schema/authoring.json) as written.
Different resource keys may coexist. Each `rule` or `ruleset` accepts one
object or a nonempty sequence of complete objects.

```yaml
rule:
  - {id: blocked, name: "Blocked", when: facts.blocked}
  - {id: expired, name: "Expired", when: facts.expired}
ruleset:
  id: admission
  mode: VETO
  rules:
    - blocked
    - expired
```

Remove imports. Emit a [normalized document](schema/language.json)
for each resource key, splitting grouped Rules and Rulesets into one
document per item. Keep `codel` only on the normalized Registry. Carry the
effective language version in the resolution context without inserting
fields into other resources. Keep `registry`, `features` and `lists` as arrays.
Validate each document. Imports neither merge fields nor change execution order.

## 2. Import groups

| Group | Required declaration in each target file |
|---|---|
| `import.rules` | At least one `rule` |
| `import.tables` | At least one [`table`](table.md) |
| `import.rulesets` | At least one `ruleset` |
| `import.pipelines` | At least one `pipeline` |
| `import.features` | A `features` collection |
| `import.lists` | A `lists` collection |
| `import.services` | A `service` definition |
| `import.models` | A [`model`](model.md) definition |
| `import.states` | A [`state`](state.md) definition |
| `import.graphs` | A [`graph`](graph.md) definition |
| `import.contents` | A [`content`](content.md) definition |

An `import` must contain at least one group. Each group contains 1–256
unique paths. Any resource may declare dependencies. A Registry is an entry
point and cannot be imported. Supply the request schema separately.

### Moving a Rule to a new file

Split the [minimal policy](overall.md#minimal-policy) under a single root.
Keep the resource bodies, IDs and references unchanged.

```text
batch/
  input-schema.yaml
  registry.yaml
  pipelines/triage.yaml
  rules/large-batch.yaml
```

Use `batch/` as the root and `registry.yaml` as the entry. Keep
`codel: "0.1"` in `registry.yaml` only. The Pipeline and Rule inherit it.

| File | Import mapping | Resource |
|---|---|---|
| `registry.yaml` | `import: {pipelines: [pipelines/triage.yaml]}` | `registry` targeting `triage` |
| `pipelines/triage.yaml` | `import: {rules: [rules/large-batch.yaml]}` | `pipeline` calling `large_batch` |
| `rules/large-batch.yaml` | Omit `import` | `rule` with ID `large_batch` |

The Pipeline uses `rules/large-batch.yaml` even inside `pipelines/`.
Reject `../rules/large-batch.yaml`. If only the Registry imports the Rule,
the Pipeline fails with `E_IMPORT_REQUIRED`.

A source file may instead put its imports in a separate first document.
Here is the equivalent `registry.yaml`.

```yaml
import:
  pipelines: [pipelines/triage.yaml]
---
codel: "0.1"
registry:
  - when: "true"
    pipeline: triage
```

Validate the first document with [import-header.json](schema/import-header.json).
Check the second with [authoring.json](schema/authoring.json). The first
document supplies imports and the second selects the language. An import
header alone cannot stand in for a resource file.

## 3. Paths and resource identity

Entry and import paths are case-sensitive ASCII labels relative to the
explicit repository root, even in nested files. Each must match
`^[A-Za-z0-9_-]+(/[A-Za-z0-9_-]+)*\.(cdl|ya?ml)$` and fit in 256 bytes.
Resolve the exact label, including extension. Load and count each label
once across parents. Never merge distinct labels as filesystem aliases.
References identify [resources by ID](overall.md#document-and-resource-constraints),
independently of filenames.

## 4. Resolution

Start from 1–256 unique entry paths. Exactly one supplied entry file must
contain the Registry. Read its `codel` declaration before checking resources,
regardless of the supplied path order. All additional roots inherit that
selection. Follow every import transitively and validate the entire reachable
set, including unused declarations. Ignore
files outside this set. Reject missing targets, wrong kinds, duplicate IDs
and cycles. Each cross-file reference requires a direct import of its target
file under the corresponding group, even if both files are entries or the
target is already reachable. Same-file references need no import.

For example, if a Pipeline calls a Rule and reads a Feature defined in
the same external file, declare both groups. Load the file once. Importing
only the Rule does not make the Feature visible to the Pipeline.

```yaml
import:
  rules: [shared/payment.yaml]
  features: [shared/payment.yaml]
```

A read in a condition or value expression counts as a reference, as does
a State step's `state` selector. In the [ingestion example](../../examples/agent-governance/knowledge-ingestion/),
the Pipeline and Rule both import the Graph and Content definitions.
Only the Rule imports the Model. Only the Pipeline imports State.

All external references require source declarations. This includes a List
whose data comes entirely from the host. Resolve the declaration before
binding. If a reachable declaration lacks a required direct import, report
`E_IMPORT_REQUIRED`. A name absent from the resolved set is unresolved.

| Limit | Maximum |
|---|---|
| Resource files in the resolved set | 512, excluding the input schema |
| Active import stack | 32 resource files, counting the entry file as level 1 |
| Original bytes per resource or input schema | 1 MiB |
| Combined original resource and input schema bytes | 16 MiB |

Shared paths count once toward file and byte limits.

### Import diagnostics

| Failure | Diagnostic |
|---|---|
| Invalid import mapping/path, missing dependency, imported input schema or import cycle | `E_INVALID_IMPORT` |
| Resource kind does not match its import group | `E_IMPORT_KIND` |
| File count, active import stack or byte bound exceeded | `E_IMPORT_LIMIT` |
| Repeated label in the supplied source collection | `E_DUPLICATE_SOURCE` |
| Conflicting resource IDs or multiple Registries | `E_DUPLICATE_ID` |
| Missing cross-file import declaration | `E_IMPORT_REQUIRED` |
| Missing or wrong-kind resource target in source or normalized policy | `E_UNRESOLVED_REFERENCE` |

Dependency failures and cycles identify the import chain. After normalization, resource
errors retain the original source label and a field pointer into the normalized document.
A source line/column is reported only when available. Normalization does not invent one.
Errors stop resolution. The resolver must never retry with a different language version.
