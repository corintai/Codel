# Writing and modifying policies

## Establish the decision

Read the request contract, existing examples and expected outcomes. Identify
units, thresholds, evaluation order, defaults, externally visible reasons, returned
fields and action intents. Reuse confirmed decisions. Ask about unresolved
choices that affect behavior, such as how to handle incomplete information.

For an edit, start at the relevant Registry and follow direct imports. Locate
existing resources, callers, variable writers and readers. For new work, use
the selected version's minimal example. Match the scope of the request, from
a standalone Rule to a complete decision.

## Reuse data and resources

For a historical metric, compare declared facts, existing Features and any
supplied provider contracts before adding another computation. Skip this
search for an ordinary condition on a known input.

- Match entity, grouping keys, units, filter, aggregation, window boundaries,
  treatment of the current request and freshness. Similar names alone do
  not establish equivalence.
- Distinguish the entity being aggregated from the key used to retrieve an
  observation. Map that key to a declared fact path of the right type.
  Preserve confirmed datasource names, field mappings and revisions.
- For a precomputed value, check the lookup contract. Keep calculation
  filters and windows in the computation that produces it. Distinguish
  missing rows, stored null, zero, incomplete coverage and provider failure.
  Add a fallback only when its meaning is established for all relevant cases.
- If a binding is unavailable, state what could not be verified. Never
  invent a provider, infer a request field from a table column, or embed
  credentials. For other external resources apply the same contract checks
  using their own topic files.

## Choose a policy form

For Codel 0.2, apply the [scope rules](../../../spec/0.2/context.md#evaluation-scope)
and [expression grammar](../../../spec/0.2/expression.md).

- Declare host-supplied decision data under the separate input schema and
  reference it through `facts`. Keep ownership and deployment records outside
  the source. Use optional Registry `description` for routing rationale.
- Use `exists(facts.roles) && "admin" in facts.roles` for an optional string
  array. Bind a whole array in a Feature filter such as `status in ${facts.statuses}`.
  Preserve the element type and the empty-array case.
- Use `feature.score != null && feature.score >= 70` for a nullable value.
  Prove the call ran before reading a Service output. A null test cannot
  handle an absent input, a bypass or an unhandled provider failure.
- Use `all` for ordered assignments and local scoring, `veto` for first-hit
  rejection. Only scored `all` conclusions can read `total_score`. Order
  Rules in `rules`. Put decision reasons only in `results.reasons` with
  explicit `code` and `visibility`. Explain individual hits from the trace.
- Keep `service` and `results` local to the current Pipeline invocation.
  Use explicit `output: vars.stock` for a shared Service response. Return
  values needed by a caller through the entry decision's `results.set`.
- Use one evaluation instant across historical windows and elapsed times.
  Reuse each Feature observation for the request. Replay only from recorded
  inputs and observations, without live calls or writes.

## Organize and connect the change

Follow the existing layout. For a new multi-file policy, a useful convention
is `registry.yaml` at the policy root and files under `pipelines/`,
`rulesets/`, `rules/` or the resource's plural import group. Keep a supplied
input schema separate. Single-file and grouped resources are valid where
the selected version permits them. Create only needed files and directories.

- Keep `codel` alongside `registry` when splitting or joining files. In
  multi-document YAML, a separate import header contains only `import`.
  Reject the old top-level `version` key. Preserve a Feature item's nested
  `version` as its revision. Resolve independent Registries separately.
- Edit locally and preserve comments, neighboring declarations, extensions,
  unrelated changes and existing entry order. Re-read after conflicting edits.
  Repeating a request should reuse the same resource when its meaning matches.
- Check direct imports at each referring file. Keep import order distinct
  from execution order. When renaming, distinguish paths, resource IDs,
  step IDs, default Service outputs and string literals.
- For an end-to-end change, trace from the entry through the actual call
  sites to the selected response. Adding a declaration alone may leave the
  decision unchanged. Check every caller of shared resources and every
  incoming path to optional reads, including skips and Router bypasses.
- Review the final diff for unintended changes to defaults, assignments,
  provider calls, State writes and intents. Keep review-only requests read-only.

## Check the source

Check YAML presentation constraints before decoding, including duplicate
keys and required block sequences. Use the schema entry points named by
the selected version. Check separate import headers, source documents and
input declarations in their respective contexts. Only the normalized
Registry retains `codel`. Never inject the field into inherited resources.
Resolve schema references relative to the containing file. Normalize imports
and grouped declarations before applying the individual resource schema.

Compare changed and preserved cases. Include threshold neighbors, missing
optional fields and provider failures where relevant. Use the [CLI](cli.md)
or [SDK](sdk.md) for available checks. After a move or shared edit, recheck
each affected entry from its own policy root.
