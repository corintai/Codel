# Codel Registry

## Language declaration

Place `codel: "0.2"` alongside `registry` in the entry file. Use a quoted
string. All entries, colocated resources and imported dependencies share
this language version. Individual routes cannot select a version. With a
[separate import header](import.md#moving-a-rule-to-a-new-file), keep
`codel` in the document containing `registry`.

## Registry selection

The `registry` key holds a nonempty ordered list. Multiple entries may
target the same Pipeline.

| Entry field | Contract |
|---|---|
| `when` | Required Boolean [expression string or condition group](expression.md) over declared facts |
| `pipeline` | Required ID of a directly visible Pipeline, independent of its filename |
| `description` | Optional string explaining the route. It cannot affect selection. |

The following source assumes a required string `facts.type` and two
[imported](import.md#4-resolution) Pipelines. The last entry catches all
remaining requests.

```yaml
codel: "0.2"
import:
  pipelines: [pipelines/credit.yaml, pipelines/other.yaml]
registry:
  - when: facts.type == "credit_application"
    pipeline: credit_offer
    description: "Assess new credit applications"
  - when: "true"
    pipeline: other_requests
```

Insert specific entries before the fallback. Moving it first shadows
all later entries. Reject `when: true` (YAML Boolean), `default: true`
and `when: vars.allowed`. A Registry has no variables or call results.
See the [entry schema](schema/language.json#/definitions/registryEntry).

Validate the entire [request](context.md) first. Registry conditions may
read only declared `facts` and test their presence with `exists`. Check
every condition and target at compile time, including unreachable entries.

Evaluate entries in order. The first true condition selects one Pipeline.
An optional final `when: "true"` entry provides a fallback. There is no
`default` field. Once selected, a [Pipeline guard](pipeline.md#24-guard-behavior)
or evaluation failure cannot restart selection.

| Situation | Result |
|---|---|
| Referenced Pipeline is missing or the ID names another resource kind | `E_UNRESOLVED_REFERENCE` before execution, even for an unreachable entry. |
| Condition has invalid syntax, references or types | Compilation fails. No entry is silently dropped. |
| Request violates the input schema | `E_INPUT_SCHEMA` before selection. |
| No entry matches | `E_NO_PIPELINE_MATCH`. No business decision is produced. |
| Selected Pipeline's guard is false | `E_PIPELINE_SKIPPED`. A later fallback is not tried. |
| A condition or selected Pipeline fails during evaluation | The error propagates. It is not converted to false, fallback or approval. |
