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
  Preserve confirmed asset names, field mappings and revisions.
- For a precomputed value, check the lookup contract. Keep calculation
  filters and windows in the computation that produces it. Distinguish
  missing rows, stored null, zero, incomplete coverage and provider failure.
  Add a fallback only when its meaning is established for all relevant cases.
- If a binding is unavailable, state what could not be verified. Never
  invent a provider, infer a request field from a table column, or embed
  credentials. For other external resources apply the same contract checks
  using their own topic files.

### Map lookup inputs and results

Keep the logical Feature `id` stable when changing providers. Confirm the
[lookup mapping](../../../spec/0.1/feature.md#lookup-keys-and-fields) against
the storage contract. Never infer a Redis key or SQL predicate from `id`.

- Put `from` beside `id`. Find the source in `feature_sources`. Match every `lookup.keys` entry once in
  `lookup.where` using `column == facts.path` or a scalar literal.
- Read `fields` on the catalog entry for SQL, hash and JSON results. Default
  to the Feature ID or set `field` to a declared name. JSON members must be
  top-level. A scalar entry declares `value` and takes no `field`.
- Keep connection settings and prefixes in bindings. Check one concrete
  request against the [expected result](../../../docs/guides/policy-authoring.md#map-a-feature-to-a-stored-value).

## Choose a policy form

For Codel 0.1, apply the [scope rules](../../../spec/0.1/context.md#evaluation-scope)
and [expression grammar](../../../spec/0.1/expression.md).

- Declare host-supplied decision data under the separate input schema and
  reference it through `facts`. Keep ownership and deployment records outside
  the source. Use optional Registry `description` for routing rationale.
- Prefer field-first membership in conditions. For an optional string array,
  use `all: [exists(facts.roles), facts.roles contains "admin"]` or
  `all: [exists(facts.roles), facts.roles not contains "guest"]`. Arrays compare
  whole scalar elements. Strings use substring matching. Preserve element
  types and handle empty arrays. Use `in` or `not in` for literal sets and
  external Lists. Keep provider columns first in Feature filters such as
  `status in facts.statuses`.
- Use `all: [feature.score != null, feature.score >= 70]` for a nullable value.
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
  Quote `when: "true"` and leading-zero identifiers. Use `all` for conjunction
  and `any` for disjunction. Put presence checks first. Use a `not` group with
  one child for logical negation. Keep `!=`, `not in` and `not contains` as
  binary operators. Block and flow sequences preserve the same Rule order.
- Write text, display names and descriptions with double quotes, as in
  `name: "Check stock"` and `vars.label: "hello"`. Leave identifiers,
  references, numbers and Booleans bare. Use `|-` for multiline
  text or `|` to retain a final newline. Avoid triple quotes. Apply
  interpolation after YAML decoding, including any retained line breaks.
  Preserve equivalent existing quoting during unrelated edits.
- Quote the entire value when YAML would interpret punctuation as syntax.
  Use `description: "Risk: high"`, `when: "facts.label == \"Order #1\""`
  and `conditions: [">= 700", "*"]`. Keep `when: facts.amount >= 100` plain.
- Use bare uppercase enums in YAML, e.g. `mode: ALL`,
  `signal: APPROVE`, `outcome: APPROVE` and `visibility: INTERNAL`.
  Quote expression literals, e.g. `all: [results.risk.status == "COMPLETED", results.risk.signal == "APPROVE"]`. Preserve keys such as `all:`, identifiers,
  Service operation IDs and the case of business strings.
- Declare request fields once, e.g. `amount: {type: INTEGER, required: true}`.
  Arrays use `items: STRING` or another scalar type. Objects use nested
  `fields`. Agree business units with the host before comparing values.
- Use a Boolean string or condition group for guards and conclusions.
  Feature row filters use `where` with the limited row predicate grammar.
  A conditional Service skips parameters and output on a miss.
- In Rule assignments, Service defaults and parameters, State values
  and decision fields, write `${facts.id}` or `${vars.limit + 1}`.
  A whole substitution preserves type even when quoted. A bare path
  here is literal text. Never wrap a `when` condition in `${...}`.
- In flow collections quote the value, e.g. `set: {vars.id: "${facts.id}"}`.
  Use `"customer-${facts.id}"` for text and `"$${facts.id}"` to display
  the placeholder itself. Multiple substitutions also produce text.
  Guard nullable values first. Never reinterpret returned data as source.
- Declare `feature`, `feature_group`, `list`, `model`, `service`, `graph` and
  `state` as nonempty sequences, even for a single item. Require `id` on every
  resource. Use `name` and `description` only for optional display text. Separate items with
  one blank line. A `feature_group` contains a `feature` sequence.
- When migrating a Feature, use its old `feature_key` as `id`, or the old
  reference `name` if it had no `feature_key`. Preserve separate display text.
  Keep opaque upstream identifiers in external metadata. For a Service or
  Feature group, move the former identifying `name` to `id`. Check [ID
  scopes](../../../spec/0.1/overall.md#document-and-resource-constraints)
  across imports. Preserve logical asset names and operation IDs.
- Keep [import groups](../../../spec/0.1/import.md#2-import-groups) plural.
  Use `features` for both Features and groups, then `lists`, `models`,
  `services`, `graphs` or `states` for the other external resources.
  Pipeline selectors such as `service: catalog.stock` and `state: attempts`
  stay scalar.
- Verify `from` on external declarations and optional `to` on Actions against the host’s catalog. Keep providers, transport
  details and physical delivery endpoints in operator-managed [bindings](../../../packages/codel-runtime/README.md#binding-contract).
- Write [Service operations](../../../spec/0.1/service.md#operation-fields)
  as a nonempty `operation` list, even for a single operation. Move the old
  map key to `id`, such as `- id: stock`. Require unique IDs per Service.
  Use `name` and `description` only for optional display text. Leave
  `service: catalog.stock` unchanged. Mark operations used in parallel reads with `read_only: true`.
- Use `response.fields` for required scalar results. List output names with
  `BOOLEAN`, `INTEGER`, `NUMBER` or `STRING`. Match fallback keys and
  types. Test missing, null and mistyped values as `INVALID_RESPONSE`.
- For [text inspection](../../../spec/0.1/service.md#text-inspection), use
  `import.services` and an explicit HTTP Service step. Remove legacy `content`
  declarations, local detectors and `content.inspect` grants. Authorize
  before sending text. Handle incomplete scans explicitly in the policy.
  For a conditional step use `output: vars.inspection` and check
  `exists(vars.inspection)` before reading fields.
- Put Service operations under `operation`. Use `service: catalog.stock`
  on a step or parallel member. Put `params` beside `service` to override
  operation defaults by name. Use scalar `operation: SET` or `operation: INCREMENT`
  only on State write steps. Read the response via `service.<step_id>` or the member ID.
  With typed fields, match every output key
  exactly in the fallback value. Use `fallback.on` only for intended error
  categories and `fallback.value` for the literal result. Test a covered
  failure, an uncovered failure and a missing mapped field separately.
  For scalar facts, guard reads with `exists(facts.scores[0])`.
- Keep bare paths in Model parameters, Graph start and
  State key. Use bare fact paths in Feature `where` predicates.
  Redis requires one nonempty string per key. For composite keys, keep the
  components separate in `where.all` and avoid `:` in each value.
- [Service parameters](../../../spec/0.1/service.md#operation-defaults)
  evaluate only at the top level. In `payload: {id: "${facts.id}"}` the
  nested ID stays literal. To send a dynamic ID, bind `id: ${facts.id}`
  in `params` and let the host construct the body.
- Preserve expression-string escapes. In a regex string double
  backslashes, e.g. `when: facts.note regex "\\bhold\\b"`.
- Choose exactly one [Feature operator](../../../spec/0.1/feature.md#field-selection)
  per new item. Use `from` and `where` for history queries and SQL
  lookups. Give a timed aggregate a `window` with `size` and `on` fields.
  Use `where.all` for multiple predicates. Separate Features,
  groups and the group's `source` and `feature` sections with a blank line.
- Share an event source through [Feature groups](../../../spec/0.1/feature.md#feature-groups).
  Put `from` beside the group ID, `where` and `timestamp` in `source`, and
  durations like `window: 10m` on member aggregates. Reference members as
  `feature.<id>` via `import.features`. Keep expressions outside the group.
- Declare Lists with `id`. Directly import every
  cross-file reference, including defaults declared by a Service.
  Host configuration supplies connections, storage and credentials.
- Write a whole variable or local Service output, never a subfield.
  A replacement invalidates old child paths. Check the exact dynamic
  scalar field with `vars.stock.available != null`. Use
  `exists(vars.stock.available)` to distinguish a present null from absence.
  Split dependent assignments into ordered Rules. Map keys evaluate
  in ASCII order against one snapshot.
- Write each step directly under `step`, e.g. `- {id: check, ruleset: risk, next: end}`.
  Use exactly one of `rule`, `ruleset`, `table`, `pipeline`, `service`, `parallel`, `state` or `route`.
  Omit nested `- step:` wrappers and `type`. The step's `name` is optional.
  Omit `entry`. When steps are present, exactly one must have no incoming edges.
  Follow explicit `next` targets independent of declaration order. Keep `end` lowercase.
  Omit `step` for a decision-only Pipeline.
- Use a standalone [table](../../../spec/0.1/table.md) and `import.tables` for
  ordered matrices. Use `table.row` for the row list. Keep `columns` and
  `conditions` plural. Supply one comparison string or `"*"` per column, one
  final default and a signal or assignment per row. Check overlapping rows,
  boundary values and the fallback. Only the first match writes variables.
- Use [parallel](../../../spec/0.1/pipeline.md#25-parallel-reads) for 2–8
  independent read-only GETs. Give each member a unique ID and a
  `service: <service_id>.<operation_id>` selector. Put `when` and `next` on the group. Read `service.<member_id>`
  after the group. Test skipped branches, timeouts and reversed reply order.
- Declare typed outputs under `action`. Import through `import.actions`
  across files. Use `results.actions` on entry decisions only, with one
  `{action: ID, params: {...}}` per ID. Omit `params` for no arguments.
  Keep routes and credentials in trusted runtime bindings. Use `SIMULATE`
  for offline route checks.
- End each `route`, `decision` and `conclusion` list with one `default: true` row.
  Each route needs `next`, including the default. A Router has no step-level
  `next` or `default`. Check for shadowed rows.
- Use local step IDs for edges, `results.check.signal` and default Service
  outputs. The same resource may be called by several distinct steps.
  Rename result reads with the step, even in nested expressions. Prove
  reachability before status, then completion before signal or match.

## Organize and connect the change

Maintain one decision policy per example. Declare external providers through
the appropriate typed resources and import them directly from the files
that use them. Keep request data in `facts`. Put synthetic provider replies,
ordered calls and named boundary cases in an adjacent `fixtures.json`.
Use the same policy and input schema with live bindings. Keep examples
that only require request data free of unnecessary provider declarations.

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
- Separate sections in every policy file with one blank line. Keep each
  Registry route, resource declaration, Pipeline step, decision row, table row
  and Service operation in its own block. Keep a condition with its result.
  Separate Rules with one blank line. Keep all fields of each Rule together,
  including `when`, `score` and `set`.
- Review the final diff for unintended changes to defaults, assignments,
  provider calls, State writes and intents. Keep review-only requests read-only.

## Check the source

For every generated or modified policy, [run `codel fmt`](cli.md#format-policy-files)
after the last edit and before final checks. If you fix a diagnostic, format
again and verify the resulting files. Formatting can change the revision.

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
and `expected.json` aligned. Follow the [fixture conventions](../../../docs/examples.md#checking-a-scenario)
for payment, fraud ring and knowledge ingestion. Compare ordered reasons
and visibility before public filtering, intents and all returned fields.
Check `state_after` against committed test storage separately.
Derive expectations independently of engine output. Compare changed and
preserved cases. Include threshold neighbors, missing
optional fields and provider failures where relevant. Use the [CLI](cli.md)
or [SDK](sdk.md) for available checks. After a move or shared edit, recheck
each affected entry from its own policy root.
