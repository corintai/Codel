# Codel Ruleset

A Ruleset calls [Rules](rule.md) in the order of `rules` and returns one
local signal. File and import order have no effect.

| Field | Type and presence |
|---|---|
| `id` | Required [ID](overall.md#document-and-resource-constraints) unique across Rules, Rulesets and Pipelines |
| `name`, `description` | Optional nonblank name and optional string description |
| `mode` | Required `all` or `veto` |
| `rules` | Required block sequence of unique Rule IDs |
| `conclusion` | Ordered rows required only for `all` |

See the [Ruleset schema](schema/language.json#/definitions/ruleset).
A Rule in another file needs a direct `import.rules` entry.

## Source syntax for `rules`

Use a nonempty YAML block sequence of unique Rule IDs. Every ID must
resolve to a Rule. The following example uses the [payment Rules](overall.md#ruleset-modes).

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

Reject flow sequences (including multiline and JSON arrays), aliases and
empty lists with `E_RULES_FORMAT`. Check presentation before YAML decoding.
Only `ruleset.rules` requires this style. The decoded array preserves
order and IDs but loses the distinction between block and flow syntax.

## Evaluation

| `mode` | Evaluation | `conclusion` |
|---|---|---|
| `all` | Run every Rule, then select a signal. A match does not stop evaluation. | Required |
| `veto` | Stop at the first match and signal `decline`. Signal `pass` if all miss. Ignore scores. | Forbidden |

Each match commits its assignments before the next Rule, conclusion or
return, including a veto hit. Errors stop execution. On success the caller
follows `next` regardless of the signal. The [Pipeline](pipeline.md) chooses how to act.

An `all` invocation has a local `total_score` only if at least one referenced
Rule declares `score`, including zero. Start at zero on each invocation and
add each matching Rule's declared score once, in order. Negative totals
are valid. A shared Rule runs separately in each invocation. Check signed 32-bit bounds after **each** addition and fail with
`E_SCORE_OVERFLOW` on overflow. If all scored Rules miss, the total stays zero.

### Veto example

Assume `blocked` and `expired` are the [two Rules in this source](import.md#1-source-structure).

```yaml
ruleset:
  id: admission
  mode: veto
  rules:
    - blocked
    - expired
```

A hit on `blocked` skips `expired`. Adding `conclusion` is invalid.
Switching to `all` requires an explicit conclusion and runs both Rules,
including assignments on a second hit.

### Order and availability

Put writers before readers. In [pricing](../../examples/risk/risk-pricing/rulesets/price-offer.yaml)
a new base-rate Rule must run before `term_premium` for the premium to
apply. A conditional writer may miss. Check `exists(vars.rate_bps)`
before reading its value unless all paths assign it. Inserting a writer
after the premium is legal syntax but changes the quote.

## Conclusions

Each row requires a [`signal`](overall.md#signals-and-outcomes)
and exactly one selector. Use a Boolean [expression string](expression.md) in
`when`, or `default: true` in exactly one final row. Condition groups are
invalid here. Select the first true row, otherwise the default. A table
containing only the default is valid.

### Available context

A conclusion sees declared facts and available variables after all Rules
have run. Only a scored invocation also exposes `total_score`. Call results,
external namespaces, `triggered_rules` and `triggered_count` are unavailable.
The caller receives [status and signal](pipeline.md#32-direct-call-results)
without a score.

Reject `rules: [blocked, expired]` even though the decoded array is
identical. Reject `when: total_score > 0` in an unscored Ruleset and
`when: results.blocked.matched` in every conclusion. To carry a match
into a conclusion, have the Rule write a variable and check its presence
or value, accounting for earlier writes in the request.
