# Codel Model

A Model requests one prediction from a specific revision of a host-bound
model. The policy decides how to use the prediction.

## Declaration

Use one `model` object. Required fields include a [resource ID](overall.md#document-and-resource-constraints)
unique within this kind and a nonblank `provider` binding name.
`description` is an optional string. For cross-file references use
[`import.models`](import.md#2-import-groups) in each referring file.

```yaml
model:
  id: submission
  provider: submission_classifier
  revision: "v3"
  params:
    link_count: facts.link_count
    text: facts.text
  fields:
    flagged: BOOLEAN
```

The [Model definition](schema/external.json#/definitions/model)
also requires these fields.

| Field | Contract |
|---|---|
| `revision` | Nonblank string selecting the exact model revision. Never substitute a different revision. |
| `params` | Nonempty map from input names to scalar paths in facts, features or upstream models. Pass only these values, preserving their types. |
| `fields` | Nonempty map from result names to `BOOLEAN`, `INTEGER`, `NUMBER` or `STRING`. |

## Input dependencies

Each input selects one scalar using `facts.<path>`, `feature.<name>` or
`model.<id>.<field>`. Declare direct imports in the referring file.
For example, `params: {amount: facts.amount, frequency: feature.count, risk: model.first.risk}`
uses a Feature and an earlier prediction. Optional facts must be guarded at the
point of use, including those reached through upstream models. A missing or
null input fails before calling the dependent model.

Compile each target into a dependency order, visiting parameters by name.
Reject cycles, missing output fields and plans larger than 128 models.
Evaluation starts only when the target is read. Shared models and features
are evaluated once per decision. Replay consumes the same ordered observations.

## Reading a prediction

Parameter and result names must be [identifiers](expression.md#operator-precedence).
Read `model.<id>.<field>`. The first read resolves all parameters and runs
inference once. Validate every declared field together. Missing, null,
nonfinite or mistyped values fail the evaluation. Only declared fields
are visible. A prediction never contributes directly to `total_score`.

The [example Rule](../../examples/agent-governance/knowledge-ingestion/rules/flagged.yaml)
reads `model.submission.flagged` only if the earlier checks miss. See
[shared evaluation rules](context.md#external-reads).

### Example and invalid edits

This Rule assumes required text and an optional integer link count.
A missing count prevents inference. Zero is a present value.

```yaml
import:
  models: [models/submission.yaml]
rule:
  id: predicted_flag
  name: "Check the classifier when the count is available"
  when: exists(facts.link_count) && model.submission.flagged
  score: 10
```

Reject `params: {text: vars.cleaned}` and `model.submission.score`.
The former needs an allowed input path. The latter needs a declared field.
Request inference through a guarded expression. Pipeline steps cannot call a Model directly. When changing `revision`, check every parameter and every
field against the new binding, including fields no Rule reads.
