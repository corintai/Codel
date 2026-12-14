# Trace your first Codel decision

## Audience

For policy authors and application developers who want to understand a
decision by reading its YAML files. No SDK or CLI installation is needed.

## Feature Overview

The [risk pricing example](../examples/risk/risk-pricing/) selects an
illustrative annual rate from a credit grade and a loan term. Follow the
request through the [0.2 specification](../spec/0.2/overall.md) using
**Facts → Variables → Results**. The expected outcomes below can be checked
by hand while the engine is under development.

## Steps

1. Open the [Registry](../examples/risk/risk-pricing/registry.yaml). Use
   `examples/risk/risk-pricing/` as the root for all imports in this policy.
   Its `codel: "0.2"` declaration selects the language for every imported
   resource. A request with `operation: credit.quote` selects `risk_pricing`.
2. Follow the import to the [Pipeline](../examples/risk/risk-pricing/pipelines/risk-pricing.yaml).
   Its entry step calls the `price_offer` Ruleset.
3. Read the [Ruleset](../examples/risk/risk-pricing/rulesets/price-offer.yaml)
   in order. In `all` mode, every Rule runs. For grade B and 24 months,
   the [grade A Rule](../examples/risk/risk-pricing/rules/grade-a-rate.yaml)
   misses and the [grade B Rule](../examples/risk/risk-pricing/rules/grade-b-rate.yaml)
   writes 550 to `vars.rate_bps`.
4. The [term premium Rule](../examples/risk/risk-pricing/rules/term-premium.yaml)
   sees that variable and adds 100 for terms over 12 months. The Ruleset
   signals `approve` because a rate now exists.
5. Return to the Pipeline's `decision` rows. The first row checks the signal
   and the variable, then returns the rate through `results.set` and requests
   `PRESENT_QUOTE`. The application decides how to show the quote.

## Inputs and Outputs

The application supplies these fields directly. The policy reads them
through `facts.*`.

```json
{"operation": "credit.quote", "grade": "B", "term_months": 24}
```

| Change from the sample | Outcome | Returned rate | Action intent |
|---|---|---|---|
| None | `approve` | 650 basis points (6.50%) | `PRESENT_QUOTE` |
| Set the term to 12 months | `approve` | 550 basis points (5.50%) | `PRESENT_QUOTE` |
| Set the grade to C | `decline` | None | None |

## FAQ

**Why does grade C produce no rate?** Neither base Rule writes a value.
The premium Rule checks `exists(vars.rate_bps)` before reading it, so
the Ruleset and Pipeline both select their defaults.

**How do I check another policy?** Choose a [scenario](../examples/README.md)
and follow its own Registry imports. The [schema index](../spec/0.2/overall.md#schemas)
lists structural checks. Execution requires a Codel 0.2 implementation.

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-14 | Trace the grade B rate calculation and two variations. |
