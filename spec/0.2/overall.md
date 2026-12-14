# Codel 0.2 language specification

Codel (Corint Decision Language) defines how a policy turns a validated
request into a decision. The default file extension is `.yaml`. Codel also
accepts `.cdl` and `.yml`. All three use YAML syntax. Use exact filenames
in [imports](import.md).

[Minimal policy](#minimal-policy) · [Resource roles](#resource-roles) · [Decision data model](#decision-data-model) · [External capabilities](#external-capabilities) · [Schemas](#schemas) · [Static checks](#static-checks) · [Worked example](#worked-example) · [Acceptance cases](#acceptance-cases)

For changes to an existing policy, see the [authoring guide](../../docs/guides/policy-authoring.md)
and [expression scope](context.md#expression-scope).

## Versions and release criteria

Declare `codel: "0.2"` once at the top level of the [Registry](registry.md)
document. This string selects the language syntax and semantics for the
entire policy. Policy revisions and SDK releases have independent versions.
The [manifest](../versions.json) lists available language versions.

All other documents in the entry file and all directly or transitively
imported files inherit that selection. Omit `codel` from those documents,
even when the value would be identical. The top-level key `version` is
invalid. A complete policy requires a Registry with an explicit language
version. Never infer it from a filename, dependency or tool default.

For an isolated resource without a Registry, validation may use a language
version supplied to the SDK or CLI, defaulting to `latest_supported`. If
no such version is available, require an explicit selection. This checks
the resource in isolation and cannot supply a missing Registry declaration.

[Version status](../README.md) applies to the language specification.
A conforming compiler must accept every valid policy and reject invalid
policies. Codel Engine must implement all semantics, including external
operations, and pass [release conformance](#release-conformance) before
claiming support for this version.

## Minimal policy

This single **source file** accepts a request with a required integer
`batch_size`. Send batches of 100 or more to review. Smaller batches pass.

```yaml
codel: "0.2"
registry:
  - when: "true"
    pipeline: triage
pipeline:
  id: triage
  name: Route batches
  entry: check
  steps:
    - step:
        id: check
        name: Check batch size
        type: rule
        rule: large_batch
        next: end
  decision:
    - when: results.large_batch.matched
      results: {outcome: review}
    - default: true
      results: {outcome: pass}
rule:
  id: large_batch
  name: Large batch
  when: facts.batch_size >= 100
```

Supply the [request schema](context.md#facts-and-results) separately.

```yaml
name: batch
fields:
  batch_size: {name: batch_size, field_type: integer, required: true}
```

For `{"batch_size": 99}` the Rule completes with `matched: false`.
At 100 it matches. Missing input fails before routing. The step ID `check`
names an edge destination. The Rule ID `large_batch` names the result.

Use [authoring.json](schema/authoring.json) for the source above. Splitting
it into three files requires [direct imports](import.md#4-resolution)
from Registry to Pipeline and Pipeline to Rule. The [credit example](#worked-example)
shows the separate **normalized** documents after resolution.

## Resource roles

| Resource | Role |
|---|---|
| [Registry](registry.md) | Select the first matching entry Pipeline from validated facts. |
| [Pipeline](pipeline.md) | Route calls and select a decision with an outcome, optional reasons, returned values and action intents. |
| [Ruleset](ruleset.md) | Evaluate every Rule in order and select a conclusion in `all`, or decline on the first hit and otherwise pass in `veto`. |
| [Rule](rule.md) | Test a condition and optionally assign variables or supply a fixed score on a match. |

### Document and resource constraints

A resolved policy contains exactly one Registry and all referenced resources.
Rule, Ruleset and Pipeline IDs share one namespace. Step IDs are local to
their Pipeline. These IDs must be unique in their scope, match `^[A-Za-z_][A-Za-z0-9_]*$`
and differ from the terminal target `end`. The same ID syntax applies
to Model, State, Graph and Content, each in its own namespace. Feature
keys, List IDs and Service names follow their resource definitions.
Supplied display names must be nonblank.

| Source key | Value in one source document | Reference from another file |
|---|---|---|
| `registry` | Nonempty sequence of entries with a sibling `codel` declaration | Entry point only |
| `pipeline` | One object | `import.pipelines` by file, `pipeline` by ID |
| `rule`, `ruleset` | One object or a nonempty sequence of objects | `import.rules`, `import.rulesets` by file, calls by ID |
| `features`, `lists` | Nonempty sequence of objects | Matching plural import group, then `feature.<key>` or `list.<id>` |
| `service` | One object | `import.services`, then call by name and operation |
| `model`, `state`, `graph`, `content` | One object per key | [Plural import group](import.md#2-import-groups), then kind and ID |

Use [file headers](import.md#1-source-structure) and the resource keys above.
The request schema and the request itself are separate inputs. `facts`, `vars` and `results` name
evaluation data. Only decision rows declare a `results` object.

The [schemas](#schemas) define decoded shapes. The references define
source syntax, cross-resource constraints and evaluation. Both apply.
Reject duplicate keys, unknown fields, invalid types and missing required
values. Maps with user-defined keys follow their declared value constraints.
Examples illustrate the rules. A new construct needs a versioned definition
of its shape, scope, evaluation order, errors and acceptance cases. Update
the corresponding schema when its decoded shape changes.
Implementations must reject unsupported constructs without changing versions
or silently ignoring fields.

## From sources to a decision

| Operation | Responsibility |
|---|---|
| `validate` | Check document shape, supplied constraints and source syntax, including [block sequences](ruleset.md#source-syntax-for-rules). |
| `resolve` | Follow explicit [imports](import.md), normalize declarations and resolve references. |
| `compile` | Check [types, scope and control flow](#static-checks) across the entire graph, including unselected branches. |
| `execute` | Validate the request, select an entry Pipeline and run its steps and decision with the required bindings. |

Tools may combine operations. Execution performs no source discovery.
An unhandled evaluation error stops the decision without returning action intents.
Use [diagnostics](errors.md) to report failures.
Enabling tracing must preserve evaluation order, short-circuit behavior,
provider calls, state changes, errors and decision results.

## Decision data model

**Facts → Variables → Results**

| Concept | Syntax | Role |
|---|---|---|
| Facts | `facts.customer.id` | Read the validated, immutable inputs shared by the entire request. |
| Variables | `vars.limit_fen` | Store intermediate calculations using Rule `set`. |
| Results | `results.admission.signal` and a decision row's `results` | Inspect direct calls and select the final outcome, returned values, reasons and actions. |

The [request schema](schema/input.json) declares inputs once. All calls
share immutable facts and mutable [request variables](context.md#request-variables).
Each Pipeline owns its [direct-call results](pipeline.md#32-direct-call-results).
Only a scored `all` Ruleset accumulates a local total. The Pipeline uses
the resulting signal to select a [decision](#decision-results).

### Signals and outcomes

A Ruleset returns a local signal. A completed child Pipeline exposes its
outcome as a signal. Only the entry Pipeline selects the final outcome.

| Value | Meaning |
|---|---|
| `approve` | Explicit approval of the decision under consideration. |
| `decline` | Explicit rejection. |
| `review` | Further assessment is recommended. |
| `hold` | Defer the decision pending more information or a prerequisite. |
| `pass` | This check raises no objection or makes no substantive decision. It grants no approval by itself. |

All five values represent completed assessments. None executes an action,
skips a step or overrides the caller's decision.

## External capabilities

Codel 0.2 defines seven external resource kinds. Their evaluation
rules apply regardless of which provider or storage backend the
[host](../../README.md#running-codel-policies) binds.

| Resource | What the policy requests | Evaluation |
|---|---|---|
| [Feature](feature.md) | A named value such as a login count for the past hour | Evaluate dependencies and apply the declared aggregation, elapsed-time, expression or lookup rules. |
| [List](list.md) | Whether a value belongs to a named collection | Query only when the condition is evaluated. A failed lookup cannot establish a negative match. |
| [Service](service.md) | The result of an operation with explicit parameters | Invoke the operation at its Pipeline step, apply the mapping and store the response at `service.<step_id>` or the specified output path. |
| [Model](model.md) | A prediction from a specific revision | Run inference on mapped facts and validate the declared result fields. |
| [State](state.md) | A keyed value shared across requests | Read on demand. Stage `set` and `increment` steps. Commit through one provider before returning the decision. |
| [Graph](graph.md) | A count of connected entities | Traverse a named relation within the hop limit. Only complete coverage exposes the distinct count. |
| [Content](content.md) | A detector finding for supplied text | Inspect the exact text once. Only a complete inspection exposes a match. |

Codel Engine determines invocation order and short-circuiting. A skipped
branch makes no call. A missing binding, missing value or failed operation
follows the relevant resource's error and fallback rules. Reading a request
field or an existing Service result never starts a new call.

The [payment example](../../examples/fraud/payment/guide.md) uses Feature,
List and Service to prepare a request. The [knowledge ingestion example](../../examples/agent-governance/knowledge-ingestion/registry.yaml)
reads Model, Graph and Content results and updates State across requests.
Pipelines reference these resources directly without redeclaring them.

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

Keep all six files in the [schema directory](schema/) together. The entry
points use [shared types](schema/common.json) and
[external resource definitions](schema/external.json).

## Static checks

Check the complete resolved graph before execution. Report the source file,
field, calling path and expected values where applicable.

- Check every identifier, literal, type and unit, even in unreachable operands.
  Validate [graph limits](pipeline.md#23-call-sites-and-graph-limits) independently of guards.
- Prove optional inputs and variables available at each read. Track presence
  through short circuits, caller guards, Rule misses, veto exits and branch
  joins. Check response expressions under their own row's condition.
- Check [call scope](pipeline.md#32-direct-call-results), including reachability
  before status and completion before match or signal. Validate comparison
  and membership literals against the called resource's possible values.
- Resolve Rule references before allowing `total_score` in a conclusion.
  Reject `results.<id>.score`, `results.<id>.total_score` and aliases everywhere.
  Declared facts such as `facts.total_score` remain ordinary data.
- Resolve [external reads](context.md#external-reads) by kind and ID.
  Verify fact paths, model field names, coverage guards and State value
  types. Reject `increment` on non-integer State, even in skipped steps.
- Require one final default in each decision and conclusion. Report shadowed
  rows, impossible score ranges and untested reachable cases separately.
  Identify uncertain coverage explicitly.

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
codel: "0.2"
registry:
  - when: facts.type == "credit_application"
    pipeline: credit_offer
```

```yaml
pipeline:
  id: credit_offer
  name: Decide the credit offer
  entry: screen
  steps:
    - step:
        id: screen
        name: Check the applicant against the blocklist
        type: ruleset
        ruleset: admission
        when: exists(facts.blocked)
        next: calculate
    - step:
        id: calculate
        name: Calculate a limit only after clearance
        type: ruleset
        ruleset: limit_table
        when: results.admission.status == "completed" && results.admission.signal == "pass"
        next: end
  decision:
    - when: results.admission.status == "completed" && results.admission.signal == "decline"
      results:
        outcome: decline
        reasons:
          - code: BLOCKLIST_HIT
            visibility: internal
    - when: results.limit_table.status == "completed" && results.limit_table.signal == "pass" && exists(vars.limit_fen)
      results:
        outcome: approve
        reasons:
          - code: LIMIT_ASSIGNED
            visibility: public
        set:
          credit_limit: {expr: vars.limit_fen}
        actions:
          - CREATE_OFFER
    - default: true
      results:
        outcome: hold
        reasons:
          - code: CHECK_INCOMPLETE
            visibility: internal
```

```yaml
ruleset:
  id: admission
  mode: veto
  rules:
    - listed_applicant
```

```yaml
rule:
  id: listed_applicant
  name: Decline a verified blocklist hit
  when: facts.blocked
```

```yaml
ruleset:
  id: limit_table
  mode: all
  rules:
    - upper_limit
    - middle_limit
    - base_limit
  conclusion:
    - when: exists(vars.limit_fen)
      signal: pass
    - default: true
      signal: hold
```

```yaml
rule:
  id: upper_limit
  name: Set the upper credit limit
  when: facts.credit_score >= 700
  set: {vars.limit_fen: 800000}
```

```yaml
rule:
  id: middle_limit
  name: Set the middle credit limit
  when: facts.credit_score >= 600 && facts.credit_score < 700
  set: {vars.limit_fen: 500000}
```

```yaml
rule:
  id: base_limit
  name: Set the base credit limit
  when: facts.credit_score < 600
  set: {vars.limit_fen: 200000}
```

The guard on `screen` proves that the optional boolean exists when
`listed_applicant` reads it. A present `false` passes the veto. A present
`true` skips `calculate` and selects the decline row. If the field is
absent, both calls are reached and skipped, so the default row returns
`hold`. A malformed input fails validation before Registry selection.

The `limit_table` Ruleset evaluates all three Rules. Their credit score ranges are
mutually exclusive and cover every valid credit score, so exactly one Rule
writes `vars.limit_fen`. The Pipeline approves only after the Ruleset
completes with `pass` and the limit exists. The selected [decision results](#decision-results)
return the limit in fen as `credit_limit` and request `CREATE_OFFER`.

## Ruleset modes

The credit example uses `veto` to stop on a hit, then `all` to apply a limit
table. Only an `all` [Ruleset](ruleset.md) with a scored Rule has a local
total. In the following example, the threshold belongs to the conclusion.
A Pipeline can use the resulting signal without knowing the threshold.

Assume `facts.amount_cents` is a required integer. The first Rule writes a
Boolean for every payment. The second scores only large payments.

```yaml
ruleset:
  id: payment_risk
  mode: all
  rules:
    - mark_large_payment
    - score_large_payment
  conclusion:
    - when: total_score >= 30
      signal: review
    - default: true
      signal: pass
```

```yaml
rule:
  id: mark_large_payment
  name: Mark a large payment
  when: "true"
  set:
    vars.large: {expr: facts.amount_cents >= 100000}
```

```yaml
rule:
  id: score_large_payment
  name: Score a large payment
  when: vars.large
  score: 30
```

## Decision results

In this fragment, `credit_risk` always completes. Its `pass` signal guarantees
that `vars.limit` and `vars.rate` were assigned. Where those guarantees do
not hold, guard reads with [status and presence checks](context.md#expression-scope).

```yaml
decision:
  - when: results.credit_risk.signal == "pass"
    results:
      outcome: approve
      reasons:
        - code: CREDIT_APPROVED
          visibility: public
      set:
        credit_limit: {expr: vars.limit}
        annual_rate: {expr: vars.rate}
      actions:
        - CREATE_OFFER

  - default: true
    results:
      outcome: decline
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
| A Registry omits `codel`, uses numeric `0.2` or names an unlisted version | Reject before resolution. |
| A Registry imports a Pipeline that imports a Rule | Both resources inherit the Registry language without declaring `codel`. |
| A non-Registry document repeats `codel: "0.2"` or uses top-level `version` | Reject the document. |
| A shared Rule is checked on its own | Use the selected language or the latest supported version for this check only. |
| A policy reads an unknown namespace | Reject the reference before execution. |
| A policy redeclares `facts` inside a Pipeline or adds an unsupported field to a Ruleset step | Reject the unsupported fields. |
| Credit decision fragment falls through to its default | Return only `outcome: decline`. Do not evaluate the approval fields or request an offer. |
| A selected `results.set` expression fails | Return the evaluation error without partial values or actions. |
| Payment example at 99999 and 100000 cents | Local totals 0 and 30 produce signals `pass` and `review` respectively. |
| An `all` Ruleset with only assignments | Run every Rule in order. Reject reads of its score. |
| A `veto` matches before the last Rule | Skip later Rules, return a local `decline` and follow the caller's `next`. |
| Two matching Rules worth 20 and 30 in one `all` Ruleset | Its conclusion sees 50. The Pipeline receives the selected signal. |
| Two Rulesets with local totals 20 and 30, both below their own review threshold of 40 | Both signal `pass`. No Pipeline total exists. |
| A direct Rule, veto or child Pipeline completes | No score fields are available to the caller. |
| A Pipeline guard, route or decision reads `total_score` or `results.payment_risk.score` | Reject before evaluation. |
| Child skipped after a prior parent write | The shared value remains unchanged. Its presence does not prove the child ran. |
| Typo in signal, duplicate default, conflicting assignment types or unguarded optional read | Reject before evaluation. |
| A Router bypasses a call on one incoming path | Reject an unconditional read of that call's status after the join. |
| Matching Rules add 2147483647, 1 and −1 | Fail on the second addition with `E_SCORE_OVERFLOW`. |
| A Rule writes two variables and one expression fails | Commit neither assignment. |
| Compare `facts.amount_fen` in `CNY_fen` with `100`, then with an amount in `USD_cent` | Interpret the literal as 100 fen. Reject the cross-currency comparison at compile time. |
| A Router bypasses a call only when `facts.manual` is true | In the [routing example](pipeline.md#4-routing-and-guarded-calls), short-circuiting protects the read on the manual path. Reversing the operands is invalid. |
| A zero divisor occurs in an evaluated expression | Return null in Feature arithmetic. Raise `E_DIVISION_BY_ZERO` in a Rule. |
| A selected row returns `hold` with an action intent | Return the outcome and the declared intent without executing the action. |

### Release conformance

Test the compiler and engine against the same version, independently of
any decision service. With controlled providers, verify both the result and
the external calls that actually occurred.

| Case | Expected behavior |
|---|---|
| A required string array contains `["admin"]`, `[]` or `[1]` | `"admin" in facts.roles` is true, false or rejected with `E_INPUT_SCHEMA` respectively. |
| A Feature row filter uses `in` with an empty fact array | No rows match. An absent required array fails before any query. |
| A null Feature is read in `feature.score != null && feature.score >= 70` | Return false. A score of 70 returns true. Each request computes the Feature once. |
| A mapped field is null, a Service is bypassed, or it times out | The null test succeeds only in the first case. Reject an unguarded read after bypass. Propagate the timeout. |
| Parent and child each write `service.lookup` | Preserve the parent's response after return. A child write to `vars.shared` is visible to the parent. |
| A window ends at a fixed cutoff and a child reads elapsed days | Include the lower boundary, exclude the upper one and use the same cutoff for elapsed time. |
| A zero-point veto hit precedes another Rule | Signal `decline` and skip the following Rule. |
| A List stores `"abc"` and receives `"abcd"` | Exact matching misses. Prefix and regex search hit. |
| A dependency redeclares `codel` or a Registry requests an unlisted version | Reject before evaluating any step or calling a connector. |
| A policy imports a Rule and a child Pipeline and calls both directly | All toolchain stages agree on the resolved graph. The compiled policy produces the specified result and actions. |
| A branch with any external operation is skipped | Codel Engine performs no lookup or invocation for the skipped operation. |
| A reached branch evaluates a Feature, a List and a Service | Codel Engine applies the declared dependencies, membership rules, parameters and result mappings using the supplied bindings. |
| A dynamic Service field used as a Boolean contains the string `"false"` | Raise `E_TYPE` when evaluating that condition. Never parse the string or select the default row. |
| A null Feature result is compared with a number in a Rule | Raise `E_TYPE` on evaluation. A short-circuited comparison performs no read. |
| A Lookup with a fallback finds no row, then a row containing SQL NULL | Return the fallback for the miss and null for the found value. |
| A negated List lookup fails | Propagate the error without turning it into a match. |
| An HTTP Service with a fallback times out | Fail the call without returning the fallback. |
| Two calls read different fields of the same Model | Invoke the pinned revision once. Reject any missing or mistyped declared field. |
| Two paths reach the same target node, and a cycle returns to the start | Count the target once and exclude the start. |
| Graph coverage or Content inspection is incomplete | Expose `complete: false`. Reject unguarded reads of `count` or `matched`. |
| A State counter is absent, then incremented by one | The decision sees one. A successful commit makes it visible to the next request. |
| A child stages a State write and the parent's selected response fails | Commit no State changes and release no intents. |
| Two requests increment the same State revision | Commit one. Return `E_STATE_CONFLICT` for the other without retrying. |
| Parent and child stage writes to different State providers | Reject the execution before either provider receives a commit. |
| A State commit times out with unknown status | Withhold the decision and intents. Leave reconciliation and retries to the host. |
| A parent and child use the same declared input | Both observe the same value regardless of writes to `vars`. |
| The compiler accepts a valid policy that Codel Engine cannot execute with valid bindings | Fail conformance and block the implementation release. |
