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

For Codel 0.1, apply the [scope rules](../../../spec/0.1/context.md#evaluation-scope)
and [expression grammar](../../../spec/0.1/expression.md).

- Declare host-supplied decision data under the separate input schema and
  reference it through `facts`. Keep ownership and deployment records outside
  the source. Use optional Registry `description` for routing rationale.
- Use `exists(facts.roles) && "admin" in facts.roles` for an optional string
  array. Bind a whole array in a Feature filter such as `status in facts.statuses`.
  Preserve the element type and the empty-array case.
- Use `feature.score != null && feature.score >= 70` for a nullable value.
  Prove the call ran before reading a Service output. A null test cannot
  handle an absent input, a bypass or an unhandled provider failure.
- Use `ALL` for ordered assignments and local scoring, `VETO` for first-hit
  rejection. Only scored `ALL` conclusions can read `total_score`. Order
  Rules in `rules`. Put decision reasons only in `results.reasons` with
  explicit `code` and `visibility`. Explain individual hits from the trace.
- Keep `service` and `results` local to the current Pipeline invocation.
  Use explicit `output: vars.stock` for a shared Service response. Return
  values needed by a caller through the entry decision's `results.set`.
- Use one evaluation instant across historical windows and elapsed times.
  Reuse each Feature observation for the request. Replay only from recorded
  inputs and observations, without live calls or writes.

## Codel 0.1 authoring checklist

- Declare `codel: "0.1"` only beside `registry`. Use the [YAML subset](../../../spec/0.1/overall.md#yaml-source).
  Quote `when: "true"`, leading-zero identifiers and conditions starting
  with `!`. Block and flow sequences preserve the same Rule order.
- Write text, display names and descriptions with double quotes, as in
  `name: "Check stock"` and `vars.label: "hello"`. Leave identifiers,
  references, numbers and Booleans bare. Use `|-` for multiline
  text or `|` to retain a final newline. Avoid triple quotes. Apply
  interpolation after YAML decoding, including any retained line breaks.
  Preserve equivalent existing quoting during unrelated edits.
- Use bare uppercase enums in YAML, e.g. `mode: ALL`,
  `signal: APPROVE`, `outcome: APPROVE` and `visibility: INTERNAL`.
  Quote expression literals, e.g. `results.risk.status == "COMPLETED" &&
  results.risk.signal == "APPROVE"`. Preserve keys such as `all:`, identifiers,
  Service operation names and the case of business strings.
- Declare request fields once, e.g. `amount: {type: INTEGER, required: true}`.
  Arrays use `items: STRING` or another scalar type. Objects use nested
  `fields`. Agree business units with the host before comparing values.
- Use a Boolean string or condition group for guards and conclusions.
  The `when` on a Feature row filter has its own limited grammar.
  A conditional Service skips parameters and output on a miss.
- In Rule assignments, Service defaults and parameters, State values
  and decision fields, write `${facts.id}` or `${vars.limit + 1}`.
  A whole substitution preserves type even when quoted. A bare path
  here is literal text. Never wrap a `when` condition in `${...}`.
- In flow collections quote the value, e.g. `set: {vars.id: "${facts.id}"}`.
  Use `"customer-${facts.id}"` for text and `"$${facts.id}"` to display
  the placeholder itself. Multiple substitutions also produce text.
  Guard nullable values first. Never reinterpret returned data as source.
- Declare Service operations under `operations`. Use `service: catalog.stock`
  on a step or parallel member. Put `params` beside `service` to override
  operation defaults by name. Reserve the standalone `operation` field
  for State writes. Read the response via `service.<step_id>` or the member ID.
  With a nonempty response mapping, match every output key
  exactly in the fallback value. Use `fallback.on` only for intended error
  categories and `fallback.value` for the literal result. Test a covered
  failure, an uncovered failure and a missing mapped field separately.
  Use zero-based literal indices in mappings such as `items[0].score`.
  For scalar facts, guard reads with `exists(facts.scores[0])`.
- Keep bare paths in Model parameters, Graph start, Content source and
  State key. Feature dimensions and nested `lookup.query_key` use
  `${facts.id}` for a typed key. Only fact paths may appear inside these
  substitutions. SQL key components reject mixed text.
- [Service parameters](../../../spec/0.1/service.md#operation-defaults)
  evaluate only at the top level. In `payload: {id: "${facts.id}"}` the
  nested ID stays literal. To send a dynamic ID, bind `id: ${facts.id}`
  in `params` and use `{"payload":{"id":${id}}}` in the JSON body template.
- Preserve expression-string escapes. In a regex string double
  backslashes, e.g. `when: facts.note regex "\\bhold\\b"`.
- Declare Lists with `id` and `datasource`. Directly import every
  cross-file reference, including defaults declared by a Service.
  Host configuration supplies connections, storage and credentials.
- Write a whole variable or local Service output, never a subfield.
  A replacement invalidates old child paths. Check the exact dynamic
  scalar field with `vars.stock.available != null`. Use
  `exists(vars.stock.available)` to distinguish a present null from absence.
  Split dependent assignments into ordered Rules. Map keys evaluate
  in ASCII order against one snapshot.
- Write each step directly under `steps`, e.g. `- {id: check, ruleset: risk, next: end}`.
  Use exactly one of `rule`, `ruleset`, `table`, `pipeline`, `service`, `parallel`, `state` or `routes`.
  Omit the `step` wrapper and `type`. The step's `name` is optional.
  Omit `entry`. When steps are present, exactly one must have no incoming edges.
  Follow explicit `next` targets independent of declaration order. Keep `end` lowercase.
  Omit `steps` for a decision-only Pipeline.
- Use a standalone [table](../../../spec/0.1/table.md) and `import.tables` for
  ordered matrices. Supply one comparison string or `"*"` per column, one
  final default and a signal or assignment per row. Check overlapping rows,
  boundary values and the fallback. Only the first match writes variables.
- Use [parallel](../../../spec/0.1/pipeline.md#25-parallel-reads) for 2–8
  independent read-only GETs. Give each member a unique ID and a
  `service: <name>.<operation>` selector. Put `when` and `next` on the group. Read `service.<member_id>`
  after the group. Test skipped branches, timeouts and reversed reply order.
- End each `routes`, `decision` and `conclusion` list with one `default: true` row.
  Each route needs `next`, including the default. A Router has no step-level
  `next` or `default`. Check for shadowed rows.
- Use local step IDs for edges, `results.check.signal` and default Service
  outputs. The same resource may be called by several distinct steps.
  Rename result reads with the step, even in nested expressions. Prove
  reachability before status, then completion before signal or match.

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
  step IDs, default Service outputs and string literals. Update paths
  inside [value expressions and text](../../../spec/0.1/expression.md#value-expressions-and-interpolation)
  without editing escaped placeholders or literal JSON payloads.
- For an end-to-end change, trace from the entry through the actual call
  sites to the selected response. Adding a declaration alone may leave the
  decision unchanged. Check every caller of shared resources and every
  incoming path to optional reads, including skips and Router bypasses.
- Review the final diff for unintended changes to defaults, assignments,
  provider calls, State writes and intents. Keep review-only requests read-only.

## Check the source

Check [scalar decoding](../../../spec/0.1/overall.md#yaml-source), key
uniqueness and forbidden tags, aliases and anchors before applying schemas.
Generic YAML loaders can silently change types. In Codel, `on`, `NO` and
dates are strings, plain `012` is invalid and `1e3` is a number.
Preserve the distinction between `1` and `1.0` for State increments.
Use the schema entry points named by the selected version.
Check separate import headers, source documents and
input declarations in their respective contexts. Only the normalized
Registry retains `codel`. Never inject the field into inherited resources.
Resolve schema references relative to the containing file. Normalize imports
and grouped declarations before applying the individual resource schema.

For repository scenarios, keep `input-schema.yaml`, the sample request
and `expected.json` aligned. Follow the [fixture conventions](../../../examples/README.md#checking-a-scenario)
for payment, fraud ring and knowledge ingestion. Compare ordered reasons
and visibility before public filtering, intents and all returned fields.
Check `state_after` against committed test storage separately.
Derive expectations independently of engine output. Compare changed and
preserved cases. Include threshold neighbors, missing
optional fields and provider failures where relevant. Use the [CLI](cli.md)
or [SDK](sdk.md) for available checks. After a move or shared edit, recheck
each affected entry from its own policy root.
