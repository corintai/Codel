# Payment Review: An Example Spanning CDL Concepts

Each payment first gathers the necessary facts, then proceeds through risk scoring and a final decision.
All files serve this single business flow. The example thresholds only illustrate language behavior.
The `amount_cents` field is measured in cents; the Schema's `number` type does not require an integer.
The main input uses 150000 cents and produces **a score of 50, `review`, and `OPEN_REVIEW`**.

## 1. How the Two Parts Connect

The current [CDL definition](../../overall.md#language-scope) specifies strict Core and online extensions separately.
`import` can only organize Core Rules, Rulesets and Pipelines; Features, Services, Lists and resource metadata
follow their respective extension definitions. There is no unified execution profile that loads them together.

The host executes the two parts in sequence:

```mermaid
flowchart TD
    Request["Original payment request"] --> Features["Feature: historical statistics, account age, stored values"]
    Features --> Online["Online Pipeline: Service calls, List conditions, zero-score fact markers"]
    Online --> Mapping["Host explicitly builds event.evidence"]
    Mapping --> Registry["Registry: select the payment Pipeline or fallback"]
    Registry --> Block["Direct Rule: check the blocklist fact"]
    Block --> Risk["Ruleset: amount, velocity and device conditions"]
    Risk --> Child["Child Pipeline: provider risk"]
    Child --> Router["Router: decide whether to allow a credit deduction"]
    Router --> Decision["Parent Pipeline: final result, reason and action intents"]
```

The online Pipeline's `pass` means fact preparation is complete; its `hold` means provider facts are unavailable.
The host still passes an explicit availability state to Core; `payment_review.decision` selects the final payment result.
Online return values are not automatically written into Core input, and child Pipeline actions do not automatically
become final actions.

## 2. Files and Entry Points

| File | Role in the flow |
|---|---|
| [request.json](request.json) | The caller's original payment request, without precomputed facts. |
| [prepared-input.json](prepared-input.json) | A snapshot of Core input computed from the fixed host data in section 4. |
| [input-schema.yaml](input-schema.yaml) | Declares input types, nested objects and optional fields. |
| [registry.yaml](registry.yaml) | Core import entry point; selects the payment policy or fallback by event type. |
| [pipelines/payment.yaml](pipelines/payment.yaml) | Parent Pipeline: direct Rule, Ruleset, child Pipeline, guards, Router and final decision. |
| [pipelines/identity-review.yaml](pipelines/identity-review.yaml) | Child Pipeline: independent local score, its own guard, local signal and actions. |
| [pipelines/unhandled.yaml](pipelines/unhandled.yaml) | Explicit fallback for non-payment events, returning `pass`. |
| [rulesets/payment-risk.yaml](rulesets/payment-risk.yaml) | Calls two Rules in order, then selects the first matching conclusion. |
| [rules/blocked-email.yaml](rules/blocked-email.yaml) | Consumes an explicit blocklist fact and adds 100 on a match. |
| [rules/payment-velocity.yaml](rules/payment-velocity.yaml) | Large-amount and historical velocity conditions; adds 50 on a match. |
| [rules/device-pattern.yaml](rules/device-pattern.yaml) | Optional device fields and string conditions; adds 25 on a match. |
| [rules/loyalty-credit.yaml](rules/loyalty-credit.yaml) | Deducts 20 points for a loyal customer; runs only when the Router allows it. |
| [rules/provider-risk.yaml](rules/provider-risk.yaml) | When the provider risk score reaches 70, contributes 40. |
| [online/features.yaml](online/features.yaml) | Aggregation, state, expression and lookup within one Feature collection. |
| [online/customer-risk.yaml](online/customer-risk.yaml) | The assess and explain operations of one HTTP Service, with mappings. |
| [online/prepare.yaml](online/prepare.yaml) | Calls the Service, saves the explanation, then calls the list-fact Ruleset. |
| [online/markers.yaml](online/markers.yaml) | Runs two zero-score Rules and uses their match records as facts. |
| [online/blocked-email.yaml](online/blocked-email.yaml) | Demonstrates dynamic list queries with `in list.blocked_emails`. |
| [online/loyal-customer.yaml](online/loyal-customer.yaml) | Uses `not in`, the trusted-customer list and computed Features. |

**Core loading convention:** Use this directory as the explicit root, with `registry.yaml` as the entry point
and `input-schema.yaml` supplied separately. All import paths are relative to this root. Resolution produces
10 Core resources; `online/` is outside the import closure. All Core resources use a single-document form,
with `version`, optional `import` and the resource definition at the same level. The parent and child Pipelines
share the import of `rules/provider-risk.yaml`, which is loaded only once; the Rule runs only at the child
Pipeline's explicit call site.

**Online loading convention:** The host separately registers the Feature collection, Service and two named Lists,
then loads the two online Rules, Ruleset and Pipeline and binds them by ID. There is no `import.features`,
`import.services` or `import.lists` here. List contents are host data; `list.<id>` does not create a list.

## 3. Concept Mapping

| CDL definition | Usage in this example |
|---|---|
| [Overall](../../overall.md) | Source version, unique resource IDs, loading closure and the complete flow from fact preparation to final decision. |
| [Import](../../import.md) | `registry.yaml` as the entry point; root-relative paths, groups, recursive dependencies, shared paths and single-document form. |
| [Rule](../../rule.md) | Boolean conditions; a match contributes a fixed score once; positive and negative scores, plus online zero-score fact markers. |
| [Ruleset](../../ruleset.md) | Ordered execution of `payment_risk.rules`, local accumulation, the first matching conclusion and a final default. |
| [Pipeline](../../pipeline.md) | Four step types, explicit next/end, Pipeline/step guards, Router, child calls, local results and final decision. |
| [Registry](../../registry.md) | First matching entry; non-payment events use an explicit `when: "true"` fallback. |
| [Expression](../../expression.md) | `all/any/not`, `&&/!`, comparisons, division, literal arrays, `exists` and regex/contains/starts_with/ends_with. Feature expressions also use `max` and dependencies. |
| [Context](../../context.md) | Core's `event`, `total_score` and `results`; online `features/service/vars/sys/env/llm`. |
| [Feature](../../feature.md) | Count/sum, a one-hour window, entity dimensions, row filters, dependent expressions, time_since, lookup and explicit fallback. |
| [Service](../../service.md) | Two operations, parameter overrides, JSON templates that preserve types, path/query encoding, response mapping, timeouts and fallback. |
| [List](../../list.md) | Blocklist `in`, exclusion with `not in` and a trusted-customer list; boolean combinations after successful queries. |
| [Metadata](../../metadata.md) | Authors, versions, maintainers and tags on online Pipelines/Rulesets/Rules; descriptive annotations do not execute actions. Core resources have no metadata. |
| [Schema](../../schema/core.json), [Input Schema](../../schema/input.json), [Import Header](../../schema/import-header.json) | Constrain resource shapes, event types and import headers respectively; reference, type and control-flow checks are still required after Schema validation. |

The online steps use namespaces as follows:

| Namespace | Usage and source |
|---|---|
| `event` | Customer, amount and currency supplied by the caller. |
| `features` | The online trusted-customer Rule reads the computed account age and trust score. |
| `service` | `service.lookup` stores the mapped assess result for the Router and explain parameters to read. |
| `vars` | The host supplies `vars.flow`; explain writes its result to `vars.review_note`. |
| `sys` | The assess parameters read the host-supplied `sys.request_id`. |
| `env` | The assess parameters read the host-supplied `env.max_score` as request context only; it does not change this example's scoring thresholds. |
| `llm` | The host supplies `llm.review_note` as existing explanatory text passed to the Service; there is no LLM call node here. |

`sys.request_id`, `env.max_score` and `llm.review_note` are host fields defined by this example's conventions.
CDL does not guarantee these fields for every host, and they cannot be written into strict Core's runtime namespaces.

## 4. Fixed Input Facts and Host Mapping

The example host supplies the following synthetic data to make results reproducible:

- `payment_history`: The regular customer `customer/001` and trusted customer `trusted/001` each have three
  settled USD transactions for 60000, 80000 and 100000 cents, all ten minutes before the current time;
  their accounts were opened approximately 400 days ago. Transactions in other currencies, unsettled
  transactions, transactions outside the window and future transactions are excluded from this example's one-hour window.
- `customer_profiles`: Both customers have a numeric `customer_trust_score` of 90; missing customers use an explicit fallback of 0.
- `blocked_emails` contains `blocked@example.test`; `trusted_customers` contains only `trusted/001`.
- The normal assess response is `{"risk":{"score":20},"available":true,"reference":"assessment/001"}`.
  The normal explain response includes `explanation: "Synthetic provider explanation"`.
- The host supplies `vars.flow: "payment-review"` and a fixed `llm.review_note`, without calling a model.
  Service URLs use illustrative domains; the host must supply actual bindings for execution.

This yields count = 3, sum = 240000, average = 80000, account_age_days = 400 and trust_score = 90.
The regular customer in the original request is not on the trusted list and therefore does not qualify for a loyalty deduction.

The host applies the following explicit mapping to produce [prepared-input.json](prepared-input.json):

| Core `event.evidence` field | Source |
|---|---|
| `blocked_email` | Whether the online `email_on_blocklist` Rule matched. |
| `loyal_customer` | Whether the online `loyal_customer_marker` Rule matched; requires absence from the blocklist, presence on the trusted list, account age and trust score conditions. |
| `payment_count_1h` | Feature `payment_count_1h`. |
| `average_amount_cents` | Feature `average_payment_1h`; written only for a non-null numeric value. |
| `provider_required` | Explicitly specified by the host for this decision; true in the main scenario. |
| `provider_available`, `provider_score` | Service `service.lookup.available`, `service.lookup.score`. |

With no historical transactions, sum and average may be null. The host omits the optional average field;
Core's `exists` and short-circuit rules prevent it from being read. There is no implicit conversion from null to 0.
Online zero-score Rules add no risk points even when they match; the Core policy performs the final positive
and negative scoring.

## 5. Walking Through the Main Flow

<!-- executable-example: payment-review -->

1. The input passes Schema validation; the Registry selects `payment_review`, whose guard requires an amount greater than 0.
2. `blocklisted_email` does not match and contributes 0. The risk Ruleset runs two Rules: the velocity condition
   matches and adds 50, while the ordinary device adds no points. The Ruleset returns its own score of 50 and a `review` signal.
3. The child Pipeline starts at 0. The provider score of 20 is below 70, so its Rule contributes 0 and the child
   Pipeline returns `pass`. The parent adds only the child's returned score of 0, without counting the child's internal Rule again.
4. The Router allows credit adjustment, but the regular customer's step guard is false, so the call is skipped.
5. The parent Pipeline's final decision selects `review` and returns the `OPEN_REVIEW` action intent and a reason.
   The host decides how to create the actual review task.

Every readable `results` entry corresponds to a call already reached in the control flow. Before reading the signal
of a child call that may have been skipped, check `status == "completed"`. The loyalty call in the branch is not
guaranteed to be reached, so the final decision does not read its result fields.

## 6. Scenario Variations and Expected Results

Unless otherwise stated, all changes below are relative to the fixed data in section 4 and the original request.

| Scenario | Change | Final score | Result | Action intent |
|---|---|---:|---|---|
| Main scenario | None | 50 | review | OPEN_REVIEW |
| Threshold boundary | Amount is 100000 cents; comparison is strictly greater than | 0 | approve | None |
| Trusted loyal customer | Change customer ID to trusted/001 | 30 | approve | None |
| Blocklist | Change email to blocked@example.test | 100 | decline | BLOCK_PAYMENT |
| Suspicious device | Change device.id to emulator-42 | 75 | decline | BLOCK_PAYMENT |
| High provider risk | Change assess score to 80 | 90 | decline | BLOCK_PAYMENT |
| Provider risk only | Amount is 50000 cents; provider score is 80 | 40 | review | OPEN_REVIEW |
| Provider explicitly not required | Set provider_required to false in the preceding scenario | 0 | approve | None |
| Provider unavailable | assess returns a complete HTTP 503 response, using the explicit fallback | 50 | hold | REQUEST_IDENTITY_CHECK |
| Missing device | Omit the entire optional device object | 50 | review | OPEN_REVIEW |
| Customer without history | Change customer to no-history and omit device | 0 | approve | None |
| Non-payment event | Change type to refund | 0 | pass | None |

On a blocklist match, the subsequent risk Ruleset and child Pipeline step guards are both false; the Router ends immediately.
When the provider is unavailable, the child Pipeline's own guard is false. Neither case runs the skipped resources,
but the reasons differ. `CHILD_REVIEW_HINT` is the child Pipeline's action intent; the parent does not automatically
include it in the final actions.

The following cases remain errors rather than selecting a default business result:

- Passing the amount as a string or explicitly supplying `average_amount_cents: null`: `E_INPUT_SCHEMA`.
- Selecting the payment Pipeline with an amount of 0: `E_PIPELINE_SKIPPED`; the Registry does not reselect the fallback.
- Service connection failure, incomplete transport or timeout: an execution error; HTTP fallback does not cover these errors.
- Missing lists, missing Feature data-source bindings, invalid references or import errors: errors as specified by the respective definitions.

Full validation uses the actual parser, import resolver, compiler and executor, with temporary SQLite databases,
local HTTP services and a controlled Redis protocol service as data sources. Enabling or disabling Trace does not
change the scores, signals, actions or match records of the checked scenarios. This example covers the currently
defined resources and execution concepts; it does not treat syntax outside the current contract, such as Sequence,
Graph, legacy api nodes or model inference, as executable capabilities.
