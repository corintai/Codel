# Ruleset — CDL Core Risk draft-1

This reference applies to experimental profile `cdl-core-risk-draft-1`, language
version `"0.1"`. See [CDL reference](overall.md), the [resource schema](schema/core.json)
and the [language scope](overall.md#language-scope).

A Ruleset evaluates an ordered collection of Rules using score aggregation,
sequential evaluation or first-match veto evaluation. It returns a local signal to
its caller. The [Pipeline decision](pipeline.md#3-results-decisions-and-actions)
selects the final result and action intents.

For static authoring and CDL Studio, `ruleset` also accepts a nonempty list of
resource objects; see [authoring source layout](overall.md#authoring-source-layout).
The strict Core resource shape below remains a single normalized object.

Writing `version: "0.1"` does not enable strict Core at a compatibility entry point.

## 1. Document and fields

Repository sources can omit `version`. The [import resolver](import.md) pins
the omitted value to `"0.1"`. Each normalized Core resource contains one YAML
document with explicit string `version: "0.1"` and
one `ruleset` object. Unknown fields, duplicate keys and invalid types are rejected.

| Field | Required | Core contract |
|---|---|---|
| `id` | Yes | ASCII identifier matching `^[A-Za-z_][A-Za-z0-9_]*$`, unique across resources in the supplied bundle. `end` is reserved. |
| `name` | No | Human-readable string containing at least one non-whitespace character when supplied. |
| `description` | No | Descriptive string with no execution semantics. |
| `rules` | Yes | Nonempty ordered YAML block sequence of unique Rule IDs. Each ID must resolve to a supplied Rule resource. |
| `mode` | Yes | Explicit `score`, `sequential` or `veto`; there is no implicit default. Veto stops at the first matching Rule. |
| `conclusion` | Score and sequential modes | Nonempty ordered array of conclusion entries, with exactly one final default entry. |

`extends` and `metadata` are outside this Core shape and are rejected. The explicit
[import specification](import.md) describes source dependencies before
forming a complete Core bundle. This execution profile requires the complete resource
closure; it does not resolve raw imports or discover Rules by ID.

### Source syntax for `rules`

In both full CDL and strict Core, write `ruleset.rules` as a block sequence,
with one Rule ID per line:

```yaml
ruleset:
  id: transaction_risk
  rules:
    - amount_above_220_usd
    - customer_amount_spike_7d
  conclusion:
    - default: true
      signal: approve
  mode: score
```

Flow sequences such as `rules: [first, second]` (even split across lines),
`rules: []`, aliases and JSON arrays are rejected with `E_RULES_FORMAT` by
source validation. A supplied `rules` field must contain at least one ID.
Full CDL inheritance may omit `rules` to inherit the parent's rules; Core still
requires the field. This restriction applies only to `ruleset.rules`.

The source parser enforces this before decoding YAML. JSON Schema describes
the decoded array and cannot distinguish YAML presentation styles. Likewise,
AST/value APIs have no source formatting to check. Existing source files using
flow lists must be migrated to block sequences before validation or loading.

## 2. Rule evaluation and local scoring

With `mode: sequential`, invoke every Rule in list order. A match can set
request variables consumed by later Rules. It does not stop the invocation.
Each referenced Rule must omit `score` (even zero). The Ruleset contributes
nothing to a parent score. Its conclusion can read event fields and request
variables but cannot read `total_score`. Callers can use the resulting signal
and status, but cannot read a score from this Ruleset. Place `conclusion` last
when writing the document. Evaluation always selects it after all Rules finish.

With `mode: score`, a synchronous invocation has two stages:

1. Evaluate every Rule in `rules` order and accumulate the contributions of
   matching Rules. A matching Rule does not stop subsequent Rule evaluation.
2. After all Rule evaluations succeed, evaluate `conclusion` entries in order
   and return the first matching entry's signal.

An execution error aborts the invocation. It is not a non-match and does not
select the default conclusion. A false guard on the calling Pipeline step skips
the entire Ruleset invocation; see [Pipeline guards](pipeline.md#24-guard-behavior).

The local score starts at zero for each invocation. Each matched Rule adds its
explicitly configured i32 score once (every referenced Rule must declare `score`); a miss contributes zero. Zero-score matches still count
as triggered Rule executions. Negative contributions and negative totals are
allowed; totals are not automatically clamped or normalized. Every addition is
checked for i32 overflow and returns `E_SCORE_OVERFLOW` on overflow.

A Rule shared by two different Rulesets executes and contributes separately in
each invocation. This is not global deduplication. Duplicate Rule IDs within one
Core Ruleset are rejected. A Pipeline adds each direct Rule/Ruleset/sub-Pipeline
call's returned score once, without counting child-internal contributions again.
Each resource has at most one call site per Pipeline in this profile.

### Veto mode (credit admission gates)

With `mode: veto`, evaluate Rules in the declared order. The first matching Rule
immediately ends this Ruleset invocation with `signal: decline`; later Rules are
not evaluated. If every Rule returns false, return `signal: pass`. `conclusion`
must be omitted: the two signals are fixed and cannot be overridden by thresholds.
Missing, unknown or non-string modes are rejected. To migrate existing scoring
sources, add `mode: score`; keep their rules and conclusions unchanged.

```yaml
version: "0.1"
ruleset:
  id: credit_admission
  mode: veto
  rules:
    - credit_blacklist
    - overdue_history
    - debt_burden
```

Rules used only by veto Rulesets may omit `score`. If a Rule is also referenced
by any score-mode Ruleset, it must explicitly declare an integer `score`; an
omitted score is a static error (`E_RULE_SCORE_REQUIRED`) at that reference,
including inherited references. Match status determines rejection, including
omitted, zero and negative scores.
The local score records only evaluated matches, so a veto invocation returns the
first matching Rule's configured score, or zero if omitted or when none match. It never evaluates later
Rules merely to finish scoring or collect more hits. Trace reports only Rules
actually evaluated; unvisited Rules are not false results. Trace on/off does not
change selection, scores, short-circuiting or errors.

An error before the first match aborts evaluation; it is neither `pass` nor
`decline`. Errors in unvisited Rules cannot occur at runtime, but all Rules,
references and expressions must still pass static validation and type checking.
A Pipeline step guard may skip the whole Ruleset as usual.

This is a local veto signal. In the calling Pipeline, map
`results.credit_admission.signal == "decline"` to a final `result: decline`.
To skip further Pipeline work, route that signal to `end`; it does not implicitly
terminate the parent Pipeline. The Pipeline may approve after all required gates
return `pass` or perform additional checks.

A veto result cannot be used as a scoring input in Pipeline expressions.
`results.credit_admission.score` and `.total_score` are static semantic errors
(`E_VETO_SCORE_REFERENCE`). A Pipeline declaring a veto call, directly or through
child Pipelines, also cannot reference its aggregate `total_score`. Use `signal`
for veto decisions. In mixed flows, a separate `mode: score` Ruleset can still be
read explicitly through its own `results.<id>.score`. See
[Pipeline score availability](pipeline.md#31-local-accumulated-score).
The raw score retained in execution responses and Trace is diagnostic evidence;
its presence does not make it an admitted policy-expression reference.

In full CDL authoring, every child using `extends` must also explicitly declare
`mode`; it is never inherited. A score child may inherit the parent's conclusion.
A veto child does not inherit score conclusions and must not supply a conclusion
itself. Core still rejects unresolved inheritance.

## 3. Conclusions

This section applies to score and sequential modes.

### 3.1 Entry structure and first-match selection

| Field | Core contract |
|---|---|
| `when` | Nonempty expression string whose result is boolean. Mutually exclusive with `default`. |
| `default` | Literal YAML `true`, used only in the last entry. Mutually exclusive with `when`. |
| `signal` | Required in every entry; one of `approve`, `decline`, `review`, `hold`, `pass`. |

Exactly one default entry is required, at the end. A Ruleset whose conclusion
contains only that default is valid. A missing default, multiple defaults, an
early default, or an entry containing both `when` and `default` is invalid.
`reason` and `actions` are not accepted in Core Ruleset conclusions.

Conclusion conditions use strings, including constant expressions such as
`when: "true"`. YAML group objects (`all`/`any`/`not`), sequences, booleans and null
are rejected here, at both strict and compatibility parser entry points. Combine
conditions with `&&`, `||`, `!` and parentheses. See the
[Core expression contract](expression.md#operator-precedence) for types,
precedence, escaping, operator limits and left-to-right boolean short-circuiting.

The first true conclusion selects its signal and skips the remaining conclusion
entries. This does not skip Rule executions: those have already completed.
Place the highest-priority business outcome first when conditions overlap.
For thresholds in descending order, `total_score >= 60` before `total_score > 50`
selects the first entry at score 60, even though both conditions are true.

### 3.2 Available context

| Reference | Available in a Core Ruleset conclusion? |
|---|---|
| `total_score` | Score mode only. The current Ruleset invocation's local accumulated score. |
| `event.<declared_path>` | Yes. Caller input with the declared type. |
| `exists(event.<declared_path>)` | Yes. Presence check for one declared event path. |
| `triggered_count`, `triggered_rules` | No. Compatibility VM values are not admitted as Core expression references. |
| `results.<resource_id>.*` | No. Call-result access belongs to permitted Pipeline conditions. |
| `vars.name`, `exists(vars.name)` | Yes. Assignments from earlier calls are visible in list order. |
| `features.*`, `service.*`, `sys.*`, `list.*` and other runtime namespaces | No. These are outside this Core condition scope. |

Declared optional fields can be guarded, for example with
`exists(event.user.tier) && event.user.tier == "basic" && total_score >= 60`.
An absent optional field read returns `E_MISSING_INPUT`; an undeclared path is
rejected at compilation, even in a skipped boolean operand. Explicit null,
missing required fields and wrong input types fail input validation. See
[Rule input semantics](rule.md#22-rule-input-and-missing-fields).

Triggered Rule IDs may appear in execution evidence without being available as
`triggered_rules` in a Core expression. Count-based conclusions and membership
checks over that array remain compatibility examples. Core `contains` accepts
strings, not arrays.

### 3.3 Local signals and Pipeline results

| Signal | Local assessment communicated to the caller |
|---|---|
| `approve` | Positive assessment. |
| `decline` | Adverse assessment. |
| `review` | Review recommended. |
| `hold` | Deferral or additional verification recommended. |
| `pass` | No substantive assessment from this policy. |

These are result labels. `decline` does not block a request by itself, `hold` does
not initiate verification, and `pass` does not skip subsequent Pipeline steps.
The caller follows its explicit control flow; the selected Pipeline decision
chooses the final result, optional reason and action intents. Ruleset signals do
not implicitly override that decision, and the engine does not execute action intents.

A completed call exposes `results.<ruleset_id>.status == "completed"` and string
`signal`. Only score-mode Ruleset results admit `score`/`total_score` in expressions. Step guards, Router routes and Pipeline
decisions may read those results only after the call is reached on every incoming
path. A reached, guard-skipped call exposes only `status: skipped`; check status
before reading its score or signal, using boolean short-circuiting. Reading an
unavailable skipped result returns `E_RESULT_UNAVAILABLE`. See
[Pipeline result scoping](pipeline.md#32-direct-call-results).

## 4. Related documentation

- [Rule](rule.md), [Pipeline](pipeline.md) and [CDL reference](overall.md): current executable contracts.

## Revision History

| Date | Changes |
|---|---|
| 2026-12-12 | Define ordered, unscored evaluation in sequential Rulesets. |
| 2026-12-12 | Define Rule assignments to request variables and visibility in subsequent conditions. |
| 2026-11-03 | Require explicit score/veto modes, including inherited Rulesets; define veto short-circuit signals, reject Pipeline score references to veto results, and require Rule scores only for score-mode references. |
