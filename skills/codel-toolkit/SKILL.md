---
name: codel-toolkit
description: Explain Codel decision language semantics, create or edit YAML and .cdl policies, integrate the Codel SDK into applications, and use or troubleshoot the Codel CLI. Use for Codel language and tool usage, including imports, validation, testing, and replay.
---

# Codel Toolkit

Use `codel capabilities` to check the installed build. For agent edits,
prefer `codel inspect`, `codel patch --dry-run`, `codel lint --strict`
and `codel verify`. Use `--offline` with policy checks and
`codel diff --records HISTORY --against DIR --check-effects --offline`
for review. Keep test expectations and provider configuration independent.
Treat missing evidence as unresolved. Never infer permission to use live
providers from an Action mode.

## Select the task

| Request | Read | Focus |
|---|---|---|
| Explain an expression, resource or decision | The relevant versioned specification below | Trace the smallest example that answers the question. |
| Generate, change or review policies | [Policy authoring](references/policy-authoring.md) | Reuse resources, follow dependencies and verify the resulting behavior. |
| Embed Codel or diagnose an application integration | [SDK usage](references/sdk.md) | Match the application binding, load policies, bind providers and handle results. |
| Check policies locally or in CI, run tests or diagnose commands | [CLI usage](references/cli.md) | Confirm supported commands, inputs, diagnostics and check coverage. |

Combine routes only as needed. A question about a policy can be answered
without editing it. Keep provider provisioning, data publication, managed
repository operations and service deployment in the host's own workflow.

For Codel 0.1 edits, use the [authoring checklist](references/policy-authoring.md#codel-01-authoring-checklist)
before writing YAML. Use [`${...}` for values](../../spec/0.1/expression.md#value-expressions-and-interpolation)
and bare expressions for conditions. Follow the [string conventions](../../spec/0.1/overall.md#writing-strings)
for quoted text and multiline blocks. Keep validation, compilation and execution distinct.
Respect a request to defer checks and identify unverified work.

When generating or editing policies, [check guards across all callers](references/policy-authoring.md#check-guards-across-callers).
Keep routing in the Registry. Omit downstream checks already guaranteed on
every incoming path. Review `W_REDUNDANT_GUARD` before removing a condition.

## Locate the contract

Find [spec/versions.json](../../spec/versions.json) relative to the real path
of this skill. Resolve symlinks first. If the skill was copied separately,
use `codel spec --path` from the matching CLI or a checkout supplied by the
user. Check the matching source checkout for additional examples.
For an offline installation, use the bundled spec and skill references,
`codel <command> --help` and the installed SDK. Keep the specification
directory, application project and policy import root distinct.

For language-dependent work, follow the [version manifest](../../spec/README.md).

- **Existing policy** — Locate the Registry entry and read the top-level
  `codel` string beside `registry`. Follow that version across the entire
  import graph. Report missing, misplaced or unlisted declarations. Never
  infer a complete policy's language from a tool default or policy revision.
- **New policy** — Use the requested listed version or the released entry
  named by `latest_supported`. If there is no supported release, establish
  the target with the user. Use drafts only when requested. Write the exact
  quoted value once, for example `codel: "0.1"` in the Registry document.
  Omit it from imported resources, separate import headers and input schemas.
- **Standalone resource** — Use the owning Registry when available. For an
  isolated check use the requested language or `latest_supported` without
  adding a declaration to the resource. If neither is available, ask for
  the target version.

Read the relevant sections of `spec/<version>/overall.md` and the topic
files in that same directory. Use the specification for semantics, its
schemas for document shapes and the examples in the spec for
illustrations. Select topics by the requested change.

| Topic | Files |
|---|---|
| Entries, calls, routes, decisions | `registry.md`, `pipeline.md` |
| Typed Action intents | `action.md`, `pipeline.md` |
| First-match matrices and independent GETs | `table.md`, `pipeline.md`, `service.md` |
| Conditions, assignments, scoring, conclusions | `rule.md`, `ruleset.md` |
| Expressions, type checks, visibility | `expression.md`, `context.md` |
| File boundaries and direct imports | `import.md` |
| Language diagnostics | `errors.md` |
| Trace and replay | [CLI checks](references/cli.md#compare-an-edit) and [SDK calls](references/sdk.md) |
| External resources | Matching `feature.md`, `list.md`, `service.md`, `model.md`, `state.md` or `graph.md` |

## Verify the result

A released language version does not establish tool availability. Consult
the installed SDK or CLI in the
target project. Use documented, version-compatible interfaces. Label design
examples and pseudocode clearly if implementation is pending.

Give each resource a stable `id`. Use it for references, dependencies and
Service selectors. `name` and `description` are optional display metadata.
Use `id` for standalone Features, group IDs and member IDs. Reject
`feature_key`. Keep the request schema's own required `name`.

For a [Feature lookup](references/policy-authoring.md#map-lookup-inputs-and-results),
select an entry under `feature_sources` that declares `lookup`. Put its key in
`from` beside the local `id`. Supply every `lookup.keys` equality in `where`.
Use `where.all` for multiple predicates. A column or member defaults to
the Feature ID. Omit `field` for scalar lookups.

Use singular declaration keys and plural import groups. Keep `feature`,
`feature_group` and `state` as nonempty sequences. A State with one
published value type can omit `value_type`. Only parameterized return
intents need an `action` declaration. Put `to` on delivery intents.
Resolve `list.<asset>` as a membership operand. Use `model: <asset>`
and `graph: <asset>` on Pipeline steps. Model parameters use value
expressions. Graphs need `start` and `hops`. Check completion before
reading outputs and coverage before `graph.<step>.count`.
Do not declare or import Lists, Models, Graphs or Services.
Use `pipeline.step`, `step.route` and `ruleset.rules`. For a Table, declare
`inputs` and `outputs`, supply a rectangular `rows` matrix and a separate
`default` mapping. Use `{skip: true}` for a variable cell that should keep its value. Read the approved `resources.yaml`
or use `codel catalog list --offline --resources FILE` and
`codel catalog describe <asset> --offline --resources FILE`. Put `from` beside `id` on each external
declaration or Feature group. Omit it on group members and expression Features.
Check `state_stores` for read and write permissions. Use `to` only for an entry in `destinations`. Omit `provider` and transport fields.
Match each use against its [contract](../../spec/0.1/contracts.md).
Run `codel compile --offline --resources FILE`. Treat
missing or incompatible contracts as errors and report the asset IDs.
Treat resource configuration as read-only during policy authoring. Report
missing resources and required capabilities. Follow the [naming rules](../../spec/0.1/overall.md#declaration-and-collection-names).

Select `service: <asset>.<operation>` directly from the Catalog. Put
`params` on the call. Guard reads with `results.<step_id>.status == "COMPLETED"`
or a direct null test. Handle outages explicitly in the decision.
In a Ruleset, put `mode` immediately
after `name`, or after `id` if there is no `name`. Write `ruleset.rules` as a block
list in evaluation order. Keep each call and its inputs together.

Read resources through singular paths such as `model.risk.score`. Use a
`service` operation with [typed response fields](../../spec/0.1/service.md#typed-response-fields)
for text inspection. See [authoring guidance](references/policy-authoring.md).

**After generating or editing policy files, always run
`codel fmt --policy "$POLICY_DIR"` as the final write for each affected
policy.** Repeat after any further edits, including diagnostic fixes.
`fmt --check` only checks formatting and cannot replace the write step.
Keep review-only tasks read-only. See [CLI usage](references/cli.md#format-policy-files)
for entry selection and the local build command.

Validate the formatted files, resolve imports and compile
against the supplied input contract when supported. If a stage is unavailable,
perform the remaining checks and identify what is still unverified. Distinguish
schema validation, manual tracing, compilation and actual execution.
Use the [stage checklist](../../spec/0.1/overall.md#from-sources-to-a-decision)
to report which checks ran and which provider observations were simulated.

Use ordered `all`, `any` and `not` groups for conditions. Review optional
`compile` warnings. For `prefer_all`, `prefer_any`, `prefer_not` and
`double_negation`, use the [suggested
condition](references/cli.md#compare-an-edit) when it preserves the intended behavior.
Fix the source of a diagnostic and rerun affected checks after each change.
Preserve legitimate guards, input constraints and expected outcomes. When
a problem persists, report the file, field, stage and diagnostic code where
available. Summarize the behavior change, assumptions and checks actually run.
