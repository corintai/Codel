# Codel language specification

Codel (Corint Decision Language) defines how a policy turns a validated
request into a decision. The default file extension is `.yaml`. Codel also
accepts `.cdl` and `.yml`. All three use YAML syntax. Use exact filenames
in [imports](import.md).

[Writing strings](#writing-strings) · [Minimal policy](#minimal-policy) · [Resource roles](#resource-roles) · [Decision data model](#decision-data-model) · [External capabilities](#external-capabilities) · [Schemas](#schemas) · [Static checks](#static-checks) · [Worked example](#worked-example) · [Acceptance cases](#acceptance-cases)

[Expression scope](context.md#expression-scope) determines which references
are valid at each point in a policy. See [built-in functions](expression.md#built-in-functions)
for call signatures, argument types and results.

## Language version

Declare `codel: "0.1"` once at the top level of the [Registry](registry.md)
document. This string selects the language syntax and semantics for the
entire policy. The language version is independent of the policy revision.
The [manifest](../versions.json) lists available language versions.

All other documents in the entry file and all directly or transitively
imported files inherit that selection. Omit `codel` from those documents,
even when the value would be identical. The top-level key `version` is
invalid. A complete policy requires a Registry with an explicit language
version. Never infer it from a filename, dependency or tool default.

For an isolated resource without a Registry, validation uses the
explicitly selected language version or `latest_supported` from the
[manifest](../README.md). If neither is available, require an explicit
selection. An isolated check cannot supply a missing Registry declaration.

## YAML source

Use UTF-8 YAML 1.2 with the following scalar rules for policies and input
contracts. Decode before applying JSON Schema. Preserve source locations.

- Accept block and flow collections. Keys must be unique strings after
  decoding. Reject explicit tags, directives, anchors, aliases, merge
  keys and empty nodes. Separate documents with `---`.
- Quoted and block scalars are strings. Only plain lowercase `true`,
  `false` and `null` denote Boolean or null values.
- Recognize decimal numbers matching
  `-?(0|[1-9][0-9]*)([.][0-9]+)?([eE][+-]?[0-9]+)?` in full.
  A fraction or exponent denotes a number, otherwise an integer.
  Reject leading-zero decimal integers, nonfinite numeric spellings
  (`.inf`, `+.inf`, `-.inf`, `.nan`, case insensitive) and out-of-range
  values. Apply [numeric limits](context.md#numeric-values) to policy
  data and the declared bounds to resource configuration.
- All remaining plain scalars are strings, including `NO`, `on` and dates.
  Quote text that could decode as a different type, such as `"012"`.
  Write `codel: "0.1"` and constant conditions such as `when: "true"`.

### Writing strings

Validation and type checking operate on decoded values. For example,
`"100"` decodes to a string and `100` to an integer.

| Field role | Example |
|---|---|
| Display name or description | `name: "Approve small orders"` |
| Text value | `vars.label: "hello"` or `vars.code: "100"` |
| Identifier or reference | `id: small_order`, `rule: small_order` |
| Enum | `mode: ALL`, `outcome: APPROVE`, `visibility: INTERNAL` |
| Boolean or number | `vars.ready: true`, `vars.count: 100` |
| Condition | `when: facts.country == "US"` |
| Typed expression or interpolated text | `vars.amount: ${facts.amount}`, `vars.label: "Order ${facts.id}"` |

Enum values are case-sensitive and use `UPPER_SNAKE_CASE`. Quoting an
enum in YAML preserves its value. Reject lowercase and mixed-case
spellings. In expressions, compare an enum with a quoted string, as in
`results.risk.signal == "APPROVE"`. Keep keys, operators, the `end` target,
identifiers and business data in their declared spelling. For example,
`mode: ALL` selects a Ruleset mode and `all:` groups conditions.

Resource IDs and Service operation IDs are case-sensitive.
For multiline text, `|` preserves line breaks and keeps a final newline
when present. Use `|-` to strip trailing line breaks. Use `>` or `>-`
only to fold ordinary line breaks into spaces. YAML has no triple-quoted
string form.

After decoding, apply [value expressions](expression.md#value-expressions-and-interpolation)
only in designated fields. `${facts.amount}` and `"${facts.amount}"`
preserve the same type. Quote substitutions inside YAML flow collections.
Use bare conditions such as `when: facts.amount > 100`.

Quote the entire string when YAML punctuation would change its meaning.
A colon followed by a space separates a mapping entry. A space before
`#` starts a comment, even inside an expression's own string literal.
At the start of a value, `!`, `&` and `*` introduce tags, anchors and aliases,
and `>` and `|` introduce block text. Quote those characters when they are
data. Inside a flow collection, also protect brackets, braces and commas
that belong to a single expression. Escape inner double quotes and
backslashes once for the YAML layer.

```yaml
description: "Risk: high #1"
when: "facts.label == \"Order #1\""
```

The condition compares the label with the complete string `Order #1`.
For [Table cells](table.md#structure), write `conditions: [">= 700", "*"]`.
Keep actual numbers, Booleans and nulls in their original types.

## Minimal policy

This single **source file** accepts a request with a required integer
`batch_size`. Send batches of 100 or more to review. Smaller batches pass.

```yaml
codel: "0.1"
registry:
  - when: "true"
    pipeline: triage
pipeline:
  id: triage
  name: "Route batches"
  step:
    - id: check
      rule: large_batch
      next: end
  decision:
    - when: results.check.matched
      results: {outcome: REVIEW}
    - default: true
      results: {outcome: PASS}
rule:
  id: large_batch
  name: "Large batch"
  when: facts.batch_size >= 100
```

Supply the [request schema](context.md#facts-and-results) separately.

```yaml
name: "batch"
fields:
  batch_size: {type: INTEGER, required: true}
```

For `{"batch_size": 99}` the Rule completes with `matched: false`.
At 100 it matches. Missing input fails before routing. The step ID `check`
identifies the call and its result. The Rule ID `large_batch` selects the definition.

Use [authoring.json](schema/authoring.json) for the source above. Splitting
it into three files requires [direct imports](import.md#4-resolution)
from Registry to Pipeline and Pipeline to Rule. The [credit example](#worked-example)
shows the separate **normalized** documents after resolution.

## Resource roles

| Resource | Role |
|---|---|
| [Registry](registry.md) | Select the first matching entry Pipeline from validated facts. |
| [Pipeline](pipeline.md) | Route calls and select a decision with an outcome, optional reasons, returned values and action intents. |
| [Action](action.md) | Define a named output intent, its parameter types and arguments. |
| [Decision Table](table.md) | Select the first matching row, write variables and return a local signal. |
| [Ruleset](ruleset.md) | Evaluate every Rule in order and select a conclusion in `ALL`, or decline on the first hit and otherwise pass in `VETO`. |
| [Rule](rule.md) | Test a condition and optionally assign variables or supply a fixed score on a match. |

### Document and resource constraints

A resolved policy contains exactly one Registry and all referenced resources.
Neither the [Registry](registry.md#registry-selection) nor its entries
accept an `id`. Each entry's `pipeline` names the target Pipeline by ID.
Every other resource requires an `id`. References and dependency checks use this ID. Optional `name` is nonblank display text and optional
`description` is a string. Display names may repeat. Neither field affects
identity or supplies a missing ID.

Rule, Ruleset, Table and Pipeline IDs share one namespace. Step IDs are local
to their Pipeline. Feature, Feature Group, List, Service, Model, State,
Graph and Action each have their own namespace across all resolved files. Standalone
Features and group members share the Feature namespace. Reject duplicate
IDs in the same namespace with `E_DUPLICATE_ID`.

Use a [resource ID](schema/common.json#/definitions/id) matching
`^[A-Za-z_][A-Za-z0-9_]*$` and reserve `end` for the terminal target.
[List IDs](list.md#identity-and-binding) also support dot-separated identifiers.
The Registry is the entry point. The [input contract](context.md) has its
own schema and requires a name.

| Source key | Value in one source document | Reference from another file |
|---|---|---|
| `registry` | Nonempty sequence of entries with a sibling `codel` declaration | Entry point only |
| `pipeline` | One object | `import.pipelines` by file, `pipeline` by ID |
| `table` | One object | `import.tables` by file, `table` by ID |
| `rule`, `ruleset` | One object or a nonempty sequence of objects | `import.rules`, `import.rulesets` by file, calls by ID |
| [`feature_group`](feature.md#feature-groups) | Nonempty sequence of shared sources and their members | `import.features`, then `feature.<id>` |
| `feature`, `list` | Nonempty sequence of objects | Matching plural import group, then `feature.<id>` or `list.<id>` |
| [`action`](action.md) | Nonempty sequence of typed output declarations | `import.actions`, then `action` by ID |
| `service` | Nonempty sequence of named Services | `import.services`, then call by Service ID and operation ID |
| `model`, `state`, `graph` | Nonempty sequence per key | [Plural import group](import.md#2-import-groups), then singular kind and ID |

### Declaration and collection names

Use singular keys for resource declarations and for the nested declarations
`service.operation`, `pipeline.step`, `step.route` and `table.row`. A sequence
indicates how many items are declared. A single item still uses the sequence
form for these four keys. Step and operation IDs identify declarations.
Routes and table rows use their position and have no ID.

Keep plural keys for file imports, ID references such as `ruleset.rules`
and `dependencies`, and data collections such as `columns`, `conditions`,
`params` and `fields`. Each external reference identifies a resource by kind and ID.
The Service selector `service: catalog.stock` and State write
`operation: INCREMENT` remain scalar values.

Each external resource
declaration is a nonempty sequence, even for a single item. A `feature_group`
contains its own `feature` sequence and shares `import.features` with standalone
Features. Each Service declares a nonempty `operation` sequence.
[Operation IDs](service.md#operation-fields) are unique within their Service.

Use [file headers](import.md#1-source-structure) and the resource keys above.
The request schema and the request itself are separate inputs. Pass the [business object](context.md#facts-and-results) directly without an envelope. `facts`, `vars` and `results` name
evaluation data. Only decision rows declare a `results` object.

The [schemas](#schemas) define decoded shapes. The references define
source syntax, cross-resource constraints and evaluation. Both apply.
Reject duplicate keys, unknown fields, invalid types and missing required
values. Maps with user-defined keys follow their declared value constraints.
Implementations must reject unsupported constructs without changing versions
or silently ignoring fields.

## From sources to a decision

| Operation | Stage | Required checks |
|---|---|---|
| `validate` | YAML parser | Apply [scalar decoding](#yaml-source), preserve integer versus number types and reject duplicate keys and prohibited YAML constructs. |
| `validate` | JSON Schema | Check decoded shapes, required fields, enums, whole identifiers and local field constraints. |
| `resolve` | Resolver | Follow explicit [imports](import.md), normalize declarations and resolve references. |
| `compile` | Compiler | Check [types, scope and control flow](#static-checks) across the entire graph, including unselected branches, effective defaults and cross-field constraints. |
| `execute` | Engine | Validate the request, select a Pipeline and check dynamic values, provider responses and State commits during evaluation. |

Schema validation alone cannot establish source types or graph validity.
For example, JSON Schema can accept `1.0` as integral. The compiler must
reject it as a [State increment](state.md#writes) while applying the explicit
[score normalization](rule.md#fields) to a Rule score.

For integer configuration fields, accept integral numeric spellings
such as `2`, `2.0` and `2e0` within the field's bounds. Normalize Rule
`score`, Graph `hops`, aggregation
`percentile` and Temporal `fallback` to
integers. Reject fractions. This exception excludes State values, Service
payloads and other policy data. [Request numbers](context.md#facts-and-results)
are decoded separately.

Execution performs no source discovery.
An unhandled evaluation error stops the decision without returning action intents.
Use [diagnostics](errors.md) to report failures.
Enabling tracing must preserve evaluation order, short-circuit behavior,
provider calls, state changes, errors and decision results.

## Decision data model

**Facts → Variables → Results**

| Concept | Syntax | Role |
|---|---|---|
| Facts | `facts.customer.id` | Read the validated, immutable inputs shared by the entire request. |
| Variables | `vars.limit_fen` | Store Rule and Table assignments and explicitly shared Service responses. |
| Results | `results.screen.signal` and a decision row's `results` | Inspect direct calls and select the final outcome, returned values, reasons and actions. |

The [request schema](schema/input.json) declares inputs once. All calls
share immutable facts and mutable [request variables](context.md#request-variables).
Each Pipeline owns its [direct-call results](pipeline.md#32-direct-call-results).
Only a scored `ALL` Ruleset accumulates a local total. The Pipeline uses
the resulting signal to select a [decision](#decision-results).

### Signals and outcomes

A Ruleset or Table returns a local signal. A completed child Pipeline exposes its
outcome as a signal. Only the entry Pipeline selects the final outcome.

| Value | Meaning |
|---|---|
| `APPROVE` | Explicit approval of the decision under consideration. |
| `DECLINE` | Explicit rejection. |
| `REVIEW` | Further assessment is recommended. |
| `HOLD` | Defer the decision pending more information or a prerequisite. |
| `PASS` | This check raises no objection or makes no substantive decision. It grants no approval by itself. |

All five values represent completed assessments. None executes an action,
skips a step or overrides the caller's decision.

## External capabilities

Codel 0.1 defines six external resource kinds. The evaluation rules below
apply regardless of which provider or storage backend the host binds.

| Resource | What the policy requests | Evaluation |
|---|---|---|
| [Feature](feature.md) | A named value such as a login count for the past hour | Evaluate dependencies and apply the declared aggregation, elapsed-time, expression or lookup rules. |
| [List](list.md) | Whether a value belongs to a named collection | Query only when the condition is evaluated. A failed lookup cannot establish a negative match. |
| [Service](service.md) | The result of an operation with explicit parameters | Invoke the operation at its Pipeline step, validate declared fields and store the response at `service.<step_id>` or the specified output path. |
| [Model](model.md) | A prediction from a host-bound model | Run inference on mapped facts, Features or upstream predictions and validate the declared result fields. |
| [State](state.md) | A keyed value shared across requests | Read on demand. Stage `SET` and `INCREMENT` steps. Commit through one provider before returning the decision. |
| [Graph](graph.md) | A count of connected entities | Traverse a named relation within the hop limit. Only complete coverage exposes the distinct count. |

Every referenced resource requires a visible declaration, including Lists.
An external declaration has two independent names. Its `id` identifies the
resource inside the policy. Its required `from` selects a logical asset in
the deployment catalog. Several declarations may read the same asset.
Select the [catalog group](contracts.md#reading-a-catalog-entry) by declaration.

| Declaration | Field | Catalog group |
|---|---|---|
| Aggregate, temporal or lookup Feature, or Feature group | `from` | `feature_sources` |
| List | `from` | `lists` |
| Graph | `from` | `graphs` |
| Model | `from` | `models` |
| Service | `from` | `services` |
| State | `from` | `state_stores` |
| Action | optional `to` | `destinations` |

Use a static [asset name](schema/common.json#/definitions/asset) comprising
one or more case-sensitive identifiers separated by dots. Dynamic paths,
templates and connector settings are invalid. Put `from` beside `id`.
A [Feature group](feature.md#feature-groups) supplies it once to all
members. Reject it on members and local expression Features. Resolve a
Service operation within the asset selected by its Service declaration.
An Action without `to` returns an intent only, even when its ID matches a
destination. An intent cannot override its declaration's `to`.

Check syntax and policy references independently of deployment. When a
catalog is supplied, check the asset name, kind, required capabilities
and [operation contracts](contracts.md). Reject a missing or incompatible asset with
`E_BINDING`. Never infer an asset from a declaration ID. The host controls
connections, authorization, caches, timeouts, wire formats and physical
delivery. Reject `provider` and transport settings in policy source.
Changes to the host configuration leave the policy revision unchanged.
Record resolved declarations and logical arguments for offline replay.

A binding must preserve the declared aggregation and matching semantics.
It cannot introduce a new declaration. Pipelines reference visible
resources directly without redeclaring them.

### Evaluation order

Evaluate steps and rows in control-flow order, operands left to right
and computed map entries in ascending ASCII key order. Use this order
for Rule assignments, selected response fields and effective Service
parameters. Stop at the first unhandled error. Do not issue speculative
calls or reorder observable operations. Only independent reads in an explicit
[parallel group](pipeline.md#25-parallel-reads) may overlap. Process the
group's replies in declaration order. Apply [Feature dependency order](feature.md#identity-and-dependencies)
on first use. A skipped
branch makes no call. A missing binding, missing value or failed operation
follows the relevant resource's error and fallback rules. Reading a request
field or an existing Service result never starts a new call.

## Schemas

Use JSON Schema Draft 7. Resolve each `$ref` relative to the file containing
it. Select the schema directory from the Registry's `codel` value. Validate
each document in its [source form](import.md#1-source-structure). Both source
and normalized schemas require `codel` and `registry` together. The resolver
checks the single Registry requirement across files.

| Document | Schema |
|---|---|
| Source with optional imports | [authoring.json](schema/authoring.json) |
| Separate import header | [import-header.json](schema/import-header.json) |
| Individual normalized resource | [language.json](schema/language.json) |
| Request field declarations | [input.json](schema/input.json) |

The entry points in the [schema directory](schema/) use [shared types](schema/common.json) and
[external resource definitions](schema/external.json).

## Static checks

Check the complete resolved graph before execution. Report the source file,
field, calling path and expected values where applicable.

- Check every identifier, literal and type, even in unreachable operands.
  Enforce [numeric ranges](context.md#numeric-values), [request depth and field count](context.md#facts-and-results),
  [Service selectors](service.md#service-invocation-in-a-pipeline), [fallback keys](service.md#output-scope)
  and [effective Lookup field names](feature.md#lookup).
  Validate [graph limits](pipeline.md#23-call-sites-and-graph-limits) independently of guards.
- Prove optional inputs and variables available at each ordinary read.
  A direct [variable null comparison](expression.md#null-comparisons)
  can establish availability for later reads. Track presence
  through short circuits, caller guards, Rule misses, veto exits and branch
  joins. Check response expressions under their own row's condition.
- Check [call scope](pipeline.md#32-direct-call-results), including reachability
  before status and completion before match or signal. Validate equality, inequality
  and membership literals against the called resource's possible values.
- Resolve Rule references before allowing `total_score` in a conclusion.
  Reject `results.<step_id>.score`, `results.<step_id>.total_score` and aliases everywhere.
  Declared facts such as `facts.total_score` remain ordinary data.
- Resolve [external reads](context.md#external-reads) through the declaration’s `from`.
  Verify fact paths, model field names, coverage guards and State value
  types. Reject `INCREMENT` on non-integer State, even in skipped steps.
- Require one final default in each `route`, `decision`, `table.row` and `conclusion` list.

## Worked example

A lender checks a blocklist before calculating a credit limit. The example
uses three fields in a validated request. The host supplies a verified
membership result as an optional boolean.

| Input | Contract |
|---|---|
| `facts.type` | Required string. The Registry selects credit applications. |
| `facts.credit_score` | Required number. This example assumes a score from 0 through 1000. |
| `facts.blocked` | Optional boolean. A verified hit is `true`, a verified miss is `false`. Omit the field if the host could not establish membership. |

Amounts are illustrative, in Chinese fen. Each block is a separate normalized
document. Together they describe one graph with no imports left to resolve.

```yaml
codel: "0.1"
registry:
  - when: facts.type == "credit_application"
    pipeline: credit_offer
```

```yaml
pipeline:
  id: credit_offer
  name: "Decide the credit offer"
  step:
    - id: screen
      name: "Check the applicant against the blocklist"
      ruleset: admission
      when: exists(facts.blocked)
      next: calculate
    - id: calculate
      name: "Calculate a limit only after clearance"
      table: limit_table
      when:
        all:
          - results.screen.status == "COMPLETED"
          - results.screen.signal == "PASS"
      next: end
  decision:
    - when:
        all:
          - results.screen.status == "COMPLETED"
          - results.screen.signal == "DECLINE"
      results:
        outcome: DECLINE
        reasons:
          - code: BLOCKLIST_HIT
            visibility: INTERNAL
    - when:
        all:
          - results.calculate.status == "COMPLETED"
          - results.calculate.signal == "PASS"
          - vars.limit_fen != null
      results:
        outcome: APPROVE
        reasons:
          - code: LIMIT_ASSIGNED
            visibility: PUBLIC
        set:
          credit_limit: ${vars.limit_fen}
        actions:
          - action: CREATE_OFFER
    - default: true
      results:
        outcome: HOLD
        reasons:
          - code: CHECK_INCOMPLETE
            visibility: INTERNAL
```

```yaml
action:
  - id: CREATE_OFFER
```

```yaml
ruleset:
  id: admission
  mode: VETO
  rules:
    - listed_applicant
```

```yaml
rule:
  id: listed_applicant
  name: "Decline a verified blocklist hit"
  when: facts.blocked
```

```yaml
table:
  id: limit_table
  columns: [facts.credit_score]
  row:
    - conditions: [">= 700"]
      set: {vars.limit_fen: 800000}
    - conditions: [">= 600"]
      set: {vars.limit_fen: 500000}
    - default: true
      set: {vars.limit_fen: 200000}
```

The guard on `screen` proves that the optional boolean exists when
`listed_applicant` reads it. A present `false` passes the veto. A present
`true` skips `calculate` and selects the decline row. If the field is
absent, both calls are reached and skipped, so the default row returns
`HOLD`. A malformed input fails validation before Registry selection.

The [Table](table.md) stops at its first match. A score of 700 matches both
thresholds, so the first row assigns 800000. Each row writes `vars.limit_fen`
and implicitly signals `PASS`. The selected [decision results](#decision-results)
return the limit in fen as `credit_limit` and request `CREATE_OFFER`.

## Ruleset modes

The credit example uses a `VETO` Ruleset, then calls a Decision Table
after clearance. The separate payment example below uses `ALL`.
Only an `ALL` [Ruleset](ruleset.md) with a scored Rule has a local
total. In the following example, the threshold belongs to the conclusion.
A Pipeline can use the resulting signal without knowing the threshold.

This example uses an inclusive threshold. Assume `facts.amount_cents`
is a required integer. The first Rule writes a Boolean for every payment.
The second scores only large payments.

```yaml
ruleset:
  id: large_payment_demo
  mode: ALL
  rules:
    - mark_large_payment
    - score_large_payment
  conclusion:
    - when: total_score >= 30
      signal: REVIEW
    - default: true
      signal: PASS
```

```yaml
rule:
  id: mark_large_payment
  name: "Mark a large payment"
  when: "true"
  set:
    vars.large: ${facts.amount_cents >= 100000}
```

```yaml
rule:
  id: score_large_payment
  name: "Score a large payment"
  when: vars.large
  score: 30
```

## Decision results

In this fragment, the step `credit_risk` always completes. Its `PASS` signal guarantees
that `vars.limit` and `vars.rate` were assigned. Where those guarantees do
not hold, guard reads with [status and presence checks](context.md#expression-scope).

```yaml
decision:
  - when: results.credit_risk.signal == "PASS"
    results:
      outcome: APPROVE
      reasons:
        - code: CREDIT_APPROVED
          visibility: PUBLIC
      set:
        credit_limit: ${vars.limit}
        annual_rate: ${vars.rate}
      actions:
        - action: CREATE_OFFER

  - default: true
    results:
      outcome: DECLINE
```

In an expression, `results.credit_risk.signal` reads a completed call. The
row's `results` key describes what the Pipeline returns. It does not shadow
the call results visible to expressions.

See [decision rows](pipeline.md#33-decision-rows-and-action-intents) for
visibility, evaluation failures and action handling.

## Acceptance cases

The credit cases assume `facts.type == "credit_application"`. The separate
[decision fragment](#decision-results) has its own default.

| Input or variation | Expected outcome |
|---|---|
| `facts.blocked` is false and scores 599, 600, 699, 700, 720 | Approve with `credit_limit` of 200000, 500000, 500000, 800000, 800000 fen respectively and request `CREATE_OFFER` |
| `facts.blocked` is true and score 720 | Skip the limit calculation and select the explicit decline row with `BLOCKLIST_HIT` |
| Optional `facts.blocked` omitted | Skip the two calls and hold without a credit limit or approval intent. |
| `facts.blocked` is null or the string "false" | Reject the invalid input before selecting a Pipeline. |
| A Registry omits `codel`, uses numeric `0.1` or names an unlisted version | Reject before resolution. |
| A Registry imports a Pipeline that imports a Rule | Both resources inherit the Registry language without declaring `codel`. |
| A non-Registry document repeats `codel: "0.1"` or uses top-level `version` | Reject the document. |
| A shared Rule is checked on its own | Use the selected language or the latest supported version for this check only. |
| A policy reads an unknown namespace | Reject the reference before execution. |
| A policy redeclares `facts` inside a Pipeline or adds an unsupported field to a Ruleset step | Reject the unsupported fields. |
| Credit decision fragment falls through to its default | Return only `outcome: DECLINE`. Do not evaluate the approval fields or request an offer. |
| A selected `results.set` expression fails | Return the evaluation error without partial values or actions. |
| [`large_payment_demo`](#ruleset-modes) at 99999 and 100000 cents | Local totals 0 and 30 produce signals `PASS` and `REVIEW` respectively. |
| An `ALL` Ruleset with only assignments | Run every Rule in order. Reject reads of its score. |
| A `VETO` matches before the last Rule | Skip later Rules, return a local `DECLINE` and follow the caller's `next`. |
| Two matching Rules worth 20 and 30 in one `ALL` Ruleset | Its conclusion sees 50. The Pipeline receives the selected signal. |
| Two Rulesets with local totals 20 and 30, both below their own review threshold of 40 | Both signal `PASS`. No Pipeline total exists. |
| A direct Rule, veto or child Pipeline completes | No score fields are available to the caller. |
| A Pipeline guard, route or decision reads `total_score` or `results.large_payment_demo.score` | Reject before evaluation. |
| Child skipped after a prior parent write | The shared value remains unchanged. Its presence does not prove the child ran. |
| Typo in signal, duplicate default, conflicting assignment types or unguarded optional read | Reject before evaluation. |
| Two steps call the same resource | Preserve separate results under their local step IDs. |
| Reorder the steps without changing any edges | Start at the unique step with no incoming edges. Preserve behavior. |
| A Router bypasses a call on one incoming path | Reject an unconditional read of that call's status after the join. |
| Matching Rules add 2147483647, 1 and −1 | Fail on the second addition with `E_SCORE_OVERFLOW`. |
| `facts.n` is integer 7 and the values are `${facts.n}`, `"${facts.n}"` and `"n=${facts.n}"` | Return integer 7, integer 7 and string `"n=7"` respectively. |
| `set: {vars.n: "${facts.n}"}` | Same value as a block assignment. A bare path in a value field is text. |
| An expression is empty, unclosed or nested, or `when` wraps its condition in `${...}` | Reject with `E_INVALID_EXPRESSION` during validation or compilation, including on a skipped path. |
| A string contains `$${facts.n}` or a fact returns the string `${facts.n}` | Both produce literal `${facts.n}` without another evaluation. |
| A [literal block](#writing-strings) contains only an integer substitution and a final newline | Stripping the newline preserves the integer. Retaining it produces text. |
| A Rule writes two variables and one expression fails | Commit neither assignment. |
| Compare `facts.amount_fen` with `100` | Compare the numeric values. The host supplies amounts in fen. |
| Source contains `on`, `"012"` or plain `012` | The first two are strings. Reject the last before schema validation. |
| A Rule ID, assignment target, import path, Feature window or operation ID ends in a decoded newline | Reject the entire value. Never trim it to obtain a match. |
| A Service declaration or call uses `customer-risk` or operation `"get score"` | Reject both spellings. Use `customer_risk` and `get_score` consistently. |
| A Service declares `response.fields` | Check field names and types at compilation and validate each mapped value before exposing the result. A missing or mistyped field triggers `INVALID_RESPONSE`. |
| A Service maps `risk` only and supplies a fallback | Accept null or a fallback value with the single key `risk`, including the explicit `on` form. Reject scalars at schema validation and mismatched object keys at compilation. |
| A Pipeline omits `step` | Run its guard and decision. Reject explicit `entry` and empty step lists. |
| A Ruleset uses `rules: [a, b]` | Evaluate in the same order as a block sequence. |
| A Router bypasses a call only when `facts.manual` is true | In the [routing example](pipeline.md#4-routing-and-guarded-calls), short-circuiting protects the read on the manual path. Reversing the operands is invalid. |
| A zero divisor occurs in an evaluated expression | Return null in Feature arithmetic. Raise `E_DIVISION_BY_ZERO` in a Rule. |
| Two providers subscribe to one Action destination. A second Action omits `to` | Return both selected intents in row order, once each, without provider metadata. |
| A selected row returns `HOLD` with an action intent | Return the outcome and the declared intent without executing the action. |

### Evaluation conformance

Conformance covers the decision or error, action intents, State changes
and the external calls made during evaluation.

| Case | Expected behavior |
|---|---|
| `round(5 / 2)` and `trunc(-2.9)` supply integer Action parameters | Return the integers `3` and `-2`. Reject a bare division as an integer parameter. |
| `all: [exists(facts.text), length(trim(facts.text)) > 0]` | An absent field skips the call. Empty or whitespace-only text fails the condition. |
| `intersects(["read"], ["read", "write"])` and `subset(["read", "write"], ["read"])` | Return true and false, respectively. |
| `max(1 / 0, 2)` | A Feature formula yields null. An ordinary expression raises `E_DIVISION_BY_ZERO`. |
| Two assignments target `vars.z` (Model read) and `vars.a` (division by zero) | Evaluate `a` first regardless of source order. No Model call or partial write. |
| A match both overflows the local score and has a failing assignment | Return `E_SCORE_OVERFLOW` before evaluating assignments. |
| Two grouped Features share a source filter and only the first has a member filter | Apply both filters to the first and only the shared filter to the second. Query each member on demand. |
| A standalone Feature and a group member have the same ID | Reject the policy with `E_DUPLICATE_ID`. |
| A Feature declares dependencies `[b, a]` and its formula also reads `a` then `c` | Visit `b`, `a`, `c` in that order, reusing each prior observation. |
| A Rule writes `vars.stock: false` and a Service targets `vars.stock.available` | Reject the nested output. A whole response can replace a compatible root. |
| A guarded Service skips after a prior write | No parameter evaluation or call. Preserve the previous value without treating it as fresh. |
| The same Service default is used at two call sites | Check availability at each use. An override prevents evaluation of that default. |
| A List is bound by the host but has no declaration | Reject with `E_UNRESOLVED_REFERENCE` before configuration. A reachable declaration missing a direct import gives `E_IMPORT_REQUIRED`. |
| A first State operation sets an unread key, then a concurrent writer changes it | Compare against the first observed revision or absence. Return `E_STATE_CONFLICT` without publishing the decision. |
| A required string array contains `["admin"]`, `[]` or `[1]` | `facts.roles contains "admin"` and `"admin" in facts.roles` are true, false or rejected with `E_INPUT_SCHEMA` respectively. |
| A Feature row filter uses `in` with an empty fact array | No rows match. An absent required array fails before any query. |
| A null Feature is read in `all: [feature.score != null, feature.score >= 70]` | Return false. A score of 70 returns true. Each request computes the Feature once. |
| A declared variable is unassigned, explicitly null or zero | `vars.limit == null` is true for the first two. `exists(vars.limit)` is true for the last two. |
| A conditional Rule writes a positive limit | Allow `all: [vars.limit != null, vars.limit > 0]` even when the Rule can miss. Reject a comparison with an undeclared variable. |
| A mapped `service.lookup.score` is null, the call is bypassed, or it times out | The null test succeeds only in the first case. Reject an unguarded read after bypass. Propagate an unhandled timeout. |
| Parent and child each write `service.lookup` | Preserve the parent's response after return. A child write to `vars.shared` is visible to the parent. |
| An INTEGER request contains `100000`, `100000.0` or `1e5` | All three inputs evaluate to the same integer. A fractional value fails before routing. |
| A Lookup or Temporal query has a fallback | Recover from query, transport and timeout failures. Propagate historical snapshot, binding and budget failures without returning a decision. |
| A Feature filter uses `status != null` | Match a string, skip a missing field and skip a null. |
| A Temporal observation precedes the cutoff by 59.1 seconds | Return zero whole minutes. |
| Three rows contain `1e16`, `1.0` and `-1e16` | Every row permutation gives SUM 1.0 and identical AVG and STDDEV results. |
| A direct Rule writes on a hit or every APPROVE Table row writes the same variable | Allow the corresponding match or signal guard. Reject if a matching Table row omits the only write. |
| A window ends at a fixed cutoff and a child reads elapsed days | Include the lower boundary, exclude the upper one and use the same cutoff for elapsed time. |
| A zero-point veto hit precedes another Rule | Signal `DECLINE` and skip the following Rule. |
| A List stores `"abc"` and receives `"abcd"` | Exact matching misses. Prefix and regex search hit. |
| A dependency redeclares `codel` or a Registry requests an unlisted version | Reject before evaluating any step or calling a connector. |
| A policy imports a Rule and a child Pipeline and calls both directly | Both direct references resolve. The calls produce the specified result and action intents. |
| A branch with any external operation is skipped | Evaluation performs no lookup or invocation for the skipped operation. |
| A reached branch evaluates a Feature, a List and a Service | Evaluation applies the declared dependencies, membership rules, parameters and response contracts using the supplied bindings. |
| A dynamic Service field used as a Boolean contains the string `"false"` | Raise `E_TYPE` when evaluating that condition. Never parse the string or select the default row. |
| A null Feature result is compared with a number in a Rule | Raise `E_TYPE` on evaluation. A short-circuited comparison performs no read. |
| A Lookup with a fallback finds no row, then a row containing SQL NULL | Return the fallback for the miss and null for the found value. |
| Two Lookups select the same field and value using different providers or different key columns | Keep their cache entries separate. |
| Three matching rows have only nulls in the selected field | Return 3 for `COUNT`, 0 for `DISTINCT` and null for every numeric aggregate. |
| A negated List lookup fails | Propagate the error without turning it into a match. |
| A Service times out | Only an explicit `TIMEOUT` fallback can recover. A plain fallback propagates the failure. |
| Two calls read different fields of the same Model | Invoke the model once. Reject any missing or mistyped declared field. |
| Two paths reach the same target node, and a cycle returns to the start | Count the target once and exclude the start. |
| Graph coverage is incomplete | Expose `complete: false`. Reject unguarded reads of `count`. |
| A State counter is absent, then incremented by one | The decision sees one. A successful commit makes it visible to the next request. |
| A child stages a State write and the parent's selected response fails | Commit no State changes and release no intents. |
| Two requests increment the same State revision | Commit one. Return `E_STATE_CONFLICT` for the other without retrying. |
| Parent and child stage writes to different State providers | Reject the execution before either provider receives a commit. |
| A State commit times out with unknown status | Withhold the decision and intents. Leave reconciliation and retries to the host. |
| A parent and child use the same declared input | Both observe the same value regardless of writes to `vars`. |
