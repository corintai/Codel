# Trace your first Codel decision

## Audience

For policy authors and application developers who want to understand a
decision by reading its YAML files. No SDK or CLI installation is needed.
To run and edit examples in a terminal, try the [interactive quickstart](guides/quickstart.md).

## Feature Overview

The [risk pricing example](../examples/policies/risk/pipelines/risk-pricing.yaml) selects an
illustrative annual rate from a credit grade and a loan term. Follow the
request through the [0.1 specification](../spec/0.1/overall.md) using
**Facts → Variables → Results**. The expected outcomes below can be checked
by hand or with the [local runner](examples.md#domain-policies).

## Steps

1. Open the [Registry](../examples/policies/risk/registry.yaml). Use
   `examples/policies/risk/` as the root for all imports in this policy.
   Its `codel: "0.1"` declaration selects the language for every imported
   resource. A request with `operation: credit.rate` selects `risk_pricing`.
2. Follow the import to the [Pipeline](../examples/policies/risk/pipelines/risk-pricing.yaml).
   Its entry step calls the `price_offer` Ruleset.
3. Read the [Ruleset](../examples/policies/risk/rulesets/price-offer.yaml)
   in order. In `ALL` mode, every Rule runs. For grade B and 24 months,
   the [grade A Rule](../examples/policies/risk/rules/grade-a-rate.yaml)
   misses and the [grade B Rule](../examples/policies/risk/rules/grade-b-rate.yaml)
   writes 550 to `vars.rate_bps`.
4. The [term premium Rule](../examples/policies/risk/rules/term-premium.yaml)
   reads the old value in `${vars.rate_bps + 100}` and adds 100 for terms over 12 months. The Ruleset
   signals `APPROVE` because a rate now exists.
5. Return to the Pipeline's `decision` rows. The first row checks the signal
   and the variable, then returns the rate through `results.set` and requests
   `PRESENT_QUOTE`. The application decides how to show the quote.

## Inputs and Outputs

The [input contract](../examples/policies/risk/input-schema.yaml)
declares the fields of the [sample request](../examples/test/risk/risk-pricing/request.json).
The application sends them directly. The policy reads them through
`facts.*`. The quotation policy requires `operation: credit.rate` for routing.
[Document access](../examples/test/security/resource-access/request.json) uses
`operation: document.read`, and [tool authorization](../examples/test/agent-governance/tool-call/request.json)
uses `operation: tool.authorize` with the tool name and verified permissions. Compare the [expected response fields](../examples/test/risk/risk-pricing/expected.json)
before changing the grade or term.

```json
{"operation": "credit.rate", "grade": "B", "term_months": 24}
```

| Change from the sample | Outcome | Returned rate | Action intent |
|---|---|---|---|
| None | `APPROVE` | 650 basis points (6.50%) | `PRESENT_QUOTE` |
| Set the term to 12 months | `APPROVE` | 550 basis points (5.50%) | `PRESENT_QUOTE` |
| Set the grade to C | `DECLINE` | None | None |

## FAQ

**Why does grade C produce no rate?** Neither base Rule writes a value.
The premium Rule checks `vars.rate_bps != null` before reading it, so
the Ruleset and Pipeline both select their defaults.

**How do I check another policy?** Choose a [scenario](examples.md)
and follow the imports from its domain Registry. The [schema index](../spec/0.1/overall.md#schemas)
lists structural checks. Execution requires a Codel 0.1 implementation.

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-20 | Link the interactive quickstart. |
| 2026-12-16 | Explain how each policy defines its request and routing fields. |
| 2026-12-16 | Use direct null checks for optional request variables. |
| 2026-12-15 | Align the language references with Codel 0.1. |
| 2026-12-14 | Show the expression used for the term premium. |
| 2026-12-14 | Link the request contract and expected pricing result. |
| 2026-12-14 | Trace the grade B rate calculation and two variations. |
