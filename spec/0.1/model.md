# Codel Model

## Declaration

Use a [Pipeline step](pipeline.md#2-supported-steps) or
[parallel member](schema/language.json#/definitions/modelCall). Resolve
`model` directly in the [Catalog](contracts.md#service-and-model) group
`models`. The selector names the asset and `id` names this invocation.
Reject standalone Model declarations, imports, output schemas and
deployment settings in policy source.

```yaml
- id: submission
  model: submission_moderation
  params:
    link_count: "${facts.link_count}"
    text: "${facts.text}"
  next: inspect
```

## Input dependencies

Use [parameter expressions](service.md#parameters) or scalar literals.
Supply the complete input signature. Reject unknown, null, non-scalar
or mistyped inputs before dispatch. Use `"${facts.text}"` for the
value of a fact. A plain `facts.text` parameter is a literal string.
Guard optional facts and import referenced Features.

A prior prediction can supply a later input. Check completion first.
Sibling reads in a parallel group cannot depend on each other.

```yaml
- id: review
  model: secondary_classifier
  when: results.submission.status == "COMPLETED"
  params: {flag: "${model.submission.flagged}"}
  next: end
```

## Reading a prediction

Run inference once when the step executes. Two steps using the same asset
are separate calls. Read the stored scalar `model.<step_id>.<field>`.
With a Catalog, project the response to exactly the published outputs
before checking scalar values. Apply the same projection to live, offline,
parallel and replayed calls, including when forwarding the whole prediction
as an object. Discard extra fields even if they contain nulls or objects.
An output named `error` is a regular prediction field. Its string value
does not change a successful call into a transport failure.
The host checks each published output against its non-null type. Missing,
nonfinite or mistyped fields are provider errors. Reject unknown output
names against the Catalog, including in null tests.

Apply the [call status and guard rules](service.md#output-scope).
A timeout or transport failure sets the output to null. A skipped call
does not evaluate its parameters. The result belongs to this Pipeline
invocation and contributes no score by itself.
