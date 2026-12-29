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

## Check guards across callers

Before adding or changing a condition, follow every Registry entry, parent
Pipeline, call step and Ruleset that reaches the resource. Keep routing tests
in the Registry, execution prerequisites on the Pipeline and business outcomes
in the decision. Check for repeated, contradictory and unreachable conditions.

- Remove a downstream conjunct only when every incoming path guarantees it
  on the same immutable facts. For example, if every route requires
  `exists(facts.income)` and `facts.income > 0`, omit both from the entry
  Pipeline. Preserve any independent checks in their original order.
- Keep guards needed by another caller. A single branch of `any`, an earlier
  variable value or a similar threshold is insufficient proof. Preserve
  short-circuit checks protecting optional fields, divisors and call outputs.
- Review `W_REDUNDANT_GUARD` at the reported source and field. Remove an empty
  optional Pipeline `when`. A Rule still requires a condition. Recompile and
  test valid, missing and boundary inputs through each caller. Verify fallback,
  skip and error behavior as well as decisions and actions. Moving tests between
  layers can change `E_NO_PIPELINE_MATCH`, `E_PIPELINE_SKIPPED` or a child's
  `SKIPPED` status.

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
  Handle a missing Lookup or Temporal result with an explicit Pipeline
  null check. Feature errors terminate evaluation. Never emit `fallback`.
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
- Read `fields` in `resources.yaml` or on the catalog entry for SQL, hash and JSON results. Default
  to the Feature ID or set `field` to a declared name. JSON members must be
  top-level. A scalar entry declares `value` and takes no `field`.
- Keep connection settings and prefixes in `resources.yaml`. Check one concrete
  request against the expected result.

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
- Use `feature.score >= 70` directly. Null scores fail this test. Arithmetic propagates null, so `facts.amount >= feature.mean * 5` also needs no guard. Keep explicit tests for missing-data decisions.
  Prove the call ran before reading a Service output. A null test cannot
  handle an absent input, a bypass or an unhandled provider failure.
- Use `ALL` for ordered assignments and local scoring, `VETO` for first-hit
  rejection. Only scored `ALL` conclusions can read `total_score`. Order
  Rules in `rules`. Put decision reasons only in `results.reasons` with
  explicit `code` and `visibility`. Explain individual hits from the trace.
- Keep `service` and `results` local to the current Pipeline invocation.
  Use explicit `output: vars.stock` for a shared Service response. Return
  values needed by a caller through the entry decision's `results.set`.
- For rolling windows use `10min` or `{type: ROLLING, size: 10, unit: MINUTE}`.
  Use `3mo` to subtract three months and `90d` for exactly 90 days. Use
  `{calendar: 3mo}` to count the current partial month plus two previous
  months. Add `include_current: false` only for completed calendar periods.
  Use server local time. Never emit `m`, `last_` or a zone field.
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
  and `- [">= 700", "*", APPROVE]`. Keep `when: facts.amount >= 100` plain.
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
- Declare `feature`, `feature_group`, `list`, `model`, `graph` and
  `state` as nonempty sequences, even for a single item. Require `id` on every
  resource. Use `name` and `description` only for optional display text. Separate items with
  one blank line. A `feature_group` contains a `feature` sequence.
- When migrating a Feature, use its old `feature_key` as `id`, or the old
  reference `name` if it had no `feature_key`. Preserve separate display text.
  Keep opaque upstream identifiers in external metadata. For a Feature group, move the former identifying `name` to `id`. Check [ID
  scopes](../../../spec/0.1/overall.md#document-and-resource-constraints)
  across imports. Preserve logical asset names and operation IDs.
- Keep [import groups](../../../spec/0.1/import.md#2-import-groups) plural.
  Use `features` for both Features and groups, `states` for State and
  `actions` for typed return intents. Resolve Lists, Models, Graphs and
  Services directly against the Catalog.
  Pipeline selectors such as `service: catalog.stock` and `state: attempts`
  stay scalar.
- Verify `from` on external Features and State and `to` on delivered Action intents against the host’s Catalog. Keep providers, transport
  details and physical delivery endpoints in the operator’s `resources.yaml`.
- Call a [Service](../../../spec/0.1/service.md) directly with
  `service: catalog.stock` and step-level `params`. Its Catalog operation
  owns the signature. Omit Service declarations, imports and recovery settings.
  Check `results.<step_id>.status == "COMPLETED"` or guard the specific
  field with `!= null`. Test failed calls, skips and contract violations separately.
  For text inspection, authorize before sending text and check the returned
  coverage flag before acting on a match.
- Use value expressions in Model parameters and bare fact paths for Graph start and State key. Use bare fact paths in Feature `where` predicates.
  Redis requires one nonempty string per key. For composite keys, keep the
  components separate in `where.all` and avoid `:` in each value.
- [Service parameters](../../../spec/0.1/service.md#parameters)
  evaluate only at the top level. In `payload: {id: "${facts.id}"}` the
  nested ID stays literal. To send a dynamic ID, bind `id: ${facts.id}`
  in `params` and let the host construct the body.
- Preserve expression-string escapes. In a regex string double
  backslashes, e.g. `when: facts.note regex "\\bhold\\b"`.
- Choose exactly one [Feature operator](../../../spec/0.1/feature.md#field-selection)
  per new item. Use `from` and `where` for history queries and SQL
  lookups. Write `window: 10min` on a timed aggregate. For a formula, use
  `expression` directly and omit the deprecated `type` and `method` selectors.
  Use `where.all` for multiple predicates. Separate Features,
  groups and the group's `source` and `feature` sections with a blank line.
- Share an event source through [Feature groups](../../../spec/0.1/feature.md#feature-groups).
  Read the event time field from the Catalog. Put `from` beside the group ID, `where` in `source`, and
  the same window syntax on member aggregates. Reference members as
  `feature.<id>` via `import.features`. Keep expressions outside the group.
- Use `facts.email in list.blocked_emails` for membership. The Catalog
  specifies the key type and matching mode. Host configuration supplies
  connections, storage and credentials.
- Write a whole variable or local Service output, never a subfield.
  A replacement invalidates old child paths. Check the exact dynamic
  scalar field with `vars.stock.available != null`. Use
  `exists(vars.stock.available)` to distinguish a present null from absence.
  Split dependent assignments into ordered Rules. Map keys evaluate
  in ASCII order against one snapshot.
- Write each step directly under `step`, e.g. `- {id: check, ruleset: risk, next: end}`.
  Use exactly one of `rule`, `ruleset`, `table`, `pipeline`, `service`, `model`, `graph`, `parallel`, `state` or `route`.
  Omit nested `- step:` wrappers and `type`. The step's `name` is optional.
  Omit `entry`. When steps are present, exactly one must have no incoming edges.
  Follow explicit `next` targets independent of declaration order. Keep `end` lowercase.
  Omit `step` for a decision-only Pipeline.
- Use a standalone [table](../../../spec/0.1/table.md) and `import.tables` for
  ordered matrices. Each entry in `rows` has one comparison or `"*"` per
  `inputs` path followed by one cell per `outputs` target (`signal` or `vars.*`).
  Use `{skip: true}` to preserve a variable in a row. In the required `default`
  mapping omit unwritten variables. Check overlapping rows,
  boundary values and the fallback. Only the first match writes variables.
- Use [parallel](../../../spec/0.1/pipeline.md#25-parallel-reads) for 2–8
  independent service reads, graph traversals or predictions. Give each
  member a unique ID. Put `when` and `next` on the group. Test skipped
  branches, timeouts and reversed reply order.
- Declare typed return intents under `action` and import those across
  files through `import.actions`. Put `to` on delivery intents. Use
  `results.actions` on entry decisions only, once per ID. Omit `params`
  for no arguments.
  Keep routes and credentials in trusted resource configuration. Use `SIMULATE`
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
Use the same policy and input schema with live resources. Keep examples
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
  Registry route, resource declaration, Pipeline step and decision row in its own block. Keep a condition with its result.
  Group Table matrix rows together, one array per line.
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
and `expected.json` aligned. Compare ordered reasons
and visibility before public filtering, intents and all returned fields.
Check `state_after` against committed test storage separately.
Derive expectations independently of engine output. Compare changed and
preserved cases. Include threshold neighbors, missing
optional fields and provider failures where relevant. Use the [CLI](cli.md)
or [SDK](sdk.md) for available checks. After a move or shared edit, recheck
each affected entry from its own policy root.
