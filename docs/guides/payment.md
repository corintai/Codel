# Payment fraud screening with Codel

The [Codel 0.1 example](../../spec/0.1/overall.md) uses two requests. The first
prepares facts through Feature, List and Service bindings. The second applies
the payment policy to immutable facts. With the supplied data, the Ruleset
scores **50 locally**. The final decision is **`REVIEW`** with the internal
reason `PAYMENT_PATTERN_REVIEW` and the intent `OPEN_REVIEW`.

## 1. Two operations in the Fraud Registry

Both requests use the same [Registry](../../examples/policies/fraud/registry.yaml) and [input contract](../../examples/policies/fraud/input-schema.yaml).
Imports resolve from `examples/policies/fraud`. The host selects the operation
and supplies the required facts for that stage.

| Operation | Input | Pipeline | Expectations |
|---|---|---|---|
| `payment.prepare` | [Raw request](../../examples/test/fraud/payment/online/request.json) | [prepare_payment](../../examples/policies/fraud/pipelines/prepare-payment.yaml) | [Prepared evidence](../../examples/test/fraud/payment/online/expected.json) |
| `payment.decide` | [Prepared request](../../examples/test/fraud/payment/request.json) | [payment](../../examples/policies/fraud/pipelines/payment.yaml) for payments, [unhandled_event](../../examples/policies/fraud/pipelines/unhandled.yaml) for other event types | [Decision](../../examples/test/fraud/payment/expected.json) |

See [both test commands](../examples.md#checking-a-scenario).

The host sets `operation` to `payment.decide` and copies `type`, `amount_cents`,
`currency`, `customer` and the optional `device`. It adds `evidence` using
the mapping below. The preparation-only fields stay in the first request. Each request starts with empty `vars`. The
existing business field `evidence` remains part of the payload. The language
binds that object at `facts.evidence` without adding another wrapper.

## 2. Online preparation

The [preparation Pipeline](../../examples/policies/fraud/pipelines/prepare-payment.yaml) calls `customer_risk.assess` and writes its response
to `service.lookup`. A step guard calls `explain` only for an available
assessment with both score and reference. The response replaces
`vars.review_note`. The preparation result exposes only a Boolean
`explanation_present` for the host, outside the second request. The step passes `flow: "payment"` as text and
`amount_cents: ${facts.amount_cents}` as an integer. In the host’s HTTP template,
`${amount_cents}` inserts that resolved parameter as a JSON number.
Feature filters compare row columns with bare fact paths, for example
`customer_id == facts.customer.id` and `currency == facts.currency`.

[preparation_markers](../../examples/policies/fraud/rulesets/payment-markers.yaml) runs two unscored Rules in order.
The [blocklist Rule](../../examples/policies/fraud/rules/check-email-membership.yaml) checks email membership.
The [loyalty Rule](../../examples/policies/fraud/rules/loyal-customer.yaml) checks the [Lists](../../examples/config/fraud/bindings.yaml)
and [Features](../../examples/policies/fraud/features/payment.yaml). Each match writes a Boolean flag.
The selected row returns both flags as explicit Booleans via `results.set`,
alongside provider availability, score, payment count and any non-null
average. A missing flag means the Rule missed. A failed List lookup
aborts evaluation.

The [settled_payments group](../../examples/policies/fraud/features/payment.yaml) shares the customer,
status and currency filters. The [payment_history binding](../../examples/config/fraud/bindings.yaml)
selects `occurred_at` for [event time](../../spec/0.1/feature.md#event-time). The two members count
payments and sum their amounts over the same hour. The average uses both
members by their Feature IDs. Both history queries bind the
string array `facts.settled_statuses`.
The sample includes only settled transactions. An empty array selects
no rows. The average formula shares the same count as the selected
response. The two null branches omit the average on both `HOLD` and `PASS`.

When the assessment times out, loses its connection or returns HTTP 5xx,
preparation returns `HOLD` with `INCOMPLETE_ASSESSMENT` and no prepared
values. Stop there. Do not construct a second request. An offline provider
can also exercise this branch with null availability or score. A live
successful reply must satisfy the [response contract](../../spec/0.1/service.md#typed-response-fields).
A valid response with `available: false` can supply the second request.

## 3. Combining risk without Pipeline scores

1. The direct [blocklist Rule](../../examples/policies/fraud/rules/blocked-email.yaml) exposes `matched`.
   A hit prevents both remaining calls and causes an explicit decline.
2. The Router sends requests requiring a provider to `identity_check`.
   The default goes straight to `risk_check`. The decision tests
   `facts.evidence.provider_required` before reading `results.identity_check`
   because the bypass creates no result. If required, the [identity child](../../examples/policies/fraud/pipelines/identity-review.yaml) checks
   provider availability. Its [Rule](../../examples/policies/fraud/rules/provider-risk.yaml) marks
   `vars.provider_high` at a provider score of 70 or more. The child returns
   a review signal on a match. A skipped child writes nothing.
3. [payment_risk](../../examples/policies/fraud/rulesets/payment-risk.yaml) runs four Rules in `ALL` mode.
   The [Registry](../../examples/policies/fraud/registry.yaml) already checks
   `facts.type == "payment"`. [Velocity](../../examples/policies/fraud/rules/payment-velocity.yaml)
   checks the amount, currency and activity.
   A match adds 50 points. [Device](../../examples/policies/fraud/rules/device-pattern.yaml)
   adds 25. Each hit also writes its flag. [Provider points](../../examples/policies/fraud/rules/provider-points.yaml)
   add 40 once when the child marked high risk.
   [Loyalty](../../examples/policies/fraud/rules/loyalty-credit.yaml) deducts 20 only for a loyal customer
   without high provider risk and without both payment hits. The two hits
   together reach 75, so loyalty cannot reverse that decline. Revisit this
   guard if weights or thresholds change.
4. The conclusion selects `DECLINE` at 70, `REVIEW` at 40 and `APPROVE` below.
   The parent checks blocklist and missing required provider data first,
   then the decline signal, provider review and payment review, in order.
   It checks completion before reading guarded signals. Only the entry
   Pipeline requests actions.

## 4. Fixed Input Facts and Host Mapping

The example host supplies the following synthetic data to make results reproducible:

- The [SQLite seed](../../examples/test/mock.py) gives `customer/001` and
  `trusted/001` three settled USD payments each, for 60000, 80000 and 100000
  cents. The `payment_history` resource reads the `payments` view, which
  returns a JSON array per customer in `records`.
  The engine applies the one-hour window, the currency filter and the list
  of accepted statuses from the request.
- The `customer_registrations` resource reads the account creation time
  from the `customers` view. Both accounts were created about 400 days ago.
  The `customer_scores` table supplies a trust score of 90 for each customer.
  The [Feature](../../examples/policies/fraud/features/payment.yaml) looks up
  the score by `customer_id`. A missing key returns `null`. The
  [loyalty rule](../../examples/policies/fraud/rules/loyal-customer.yaml) checks for `null`
  before comparing the score with 80. A lookup failure stops evaluation.
- `blocked_emails` contains `blocked@example.test`; `trusted_customers` contains only `trusted/001`.
- The projected assess fixture is `{"score":20,"available":true,"reference":"assessment/001"}`.
  The projected explain fixture includes `text: "Synthetic provider explanation"`.
- The host supplies the request ID, score limit, review note and accepted statuses in the [preparation request](../../examples/test/fraud/payment/online/request.json).
  The [Fraud bindings](../../examples/config/fraud/bindings.yaml) route `customer_risk`
  through `CORINT_SCENARIO_CHECKS`. The local runner sets it to the mock server.

This yields count = 3, sum = 240000, average = 80000, account_age_days = 400 and trust_score = 90.
The regular customer in the original request is not on the trusted list and therefore does not qualify for a loyalty deduction.

The host applies the following explicit mapping to produce [the decision request](../../examples/test/fraud/payment/request.json):

| Prepared `facts.evidence` field | Source |
|---|---|
| `blocked_email` | Returned `blocked_email` flag. |
| `loyal_customer` | Returned `loyal_customer` flag. A match requires absence from the blocklist, presence on the trusted list, account age and trust score conditions. |
| `payment_count_1h` | Returned `payment_count_1h`. |
| `average_amount_cents` | Copy `average_amount_cents` only when the selected row returns it. |
| `provider_required` | Explicitly specified by the host for this decision; true in the main scenario. |
| `provider_available`, `provider_score` | Returned fields mapped from `service.lookup.available` and `service.lookup.score`. |

With no historical transactions, sum and average may be null. The host omits the optional average field;
Codel’s `exists` and short-circuit rules prevent it from being read. There is no implicit conversion from null to 0.

## 5. Walking through the main flow

The Registry selects `payment` for a payment of 150000 cents. The blocklist
misses. The provider is required and available, with a score of 20, so the
child returns `PASS`. Three recent payments trigger the velocity Rule.
The ordinary device, low provider score and absence of loyalty leave the
local total at 50. Its `REVIEW` signal selects the payment-pattern reason.
The host decides how to handle `OPEN_REVIEW`.

## 6. Scenario Variations and Expected Results

Unless otherwise stated, all changes below are relative to the fixed data in section 4 and the original request.

| Scenario | Change | Ruleset total | Result | Action intent |
|---|---|---:|---|---|
| Main scenario | None | 50 | REVIEW | OPEN_REVIEW |
| Threshold boundary | Amount is 100000 cents; comparison is strictly greater than | 0 | APPROVE | None |
| Trusted loyal customer | Change customer ID to trusted/001 | 30 | APPROVE | None |
| Blocklist | Change email to blocked@example.test | SKIPPED | DECLINE | BLOCK_PAYMENT |
| Suspicious device | Change device.id to emulator-42 | 75 | DECLINE | BLOCK_PAYMENT |
| High provider risk | Change assess score to 80 | 90 | DECLINE | BLOCK_PAYMENT |
| Provider risk only | Amount is 50000 cents; provider score is 80 | 40 | REVIEW | OPEN_REVIEW |
| Provider explicitly not required | Set provider_required to false in the preceding scenario | 0 | APPROVE | None |
| Null trust score | Trusted customer with a stored null trust score and otherwise identical history | 50 | REVIEW | OPEN_REVIEW |
| Missing assessment field | Offline fixture supplies only `{"available":false}` | SKIPPED | HOLD during preparation | None |
| Missing reference | An offline fixture omits `reference`. Skip explanation and return `explanation_present: false`. | 50 | REVIEW | OPEN_REVIEW |
| Provider unavailable | assess returns `available: false` and a score | 50 | HOLD | REQUEST_IDENTITY_CHECK |
| Loyalty cannot reverse a decline | Trusted customer with emulator-42 | 75 | DECLINE | BLOCK_PAYMENT |
| Loyalty cannot reverse provider review | Trusted customer, amount 50000 and provider score 70 | 40 | REVIEW | OPEN_REVIEW |
| Missing device | Omit the entire optional device object | 50 | REVIEW | OPEN_REVIEW |
| Empty status filter | Supply `settled_statuses: []`. Count is zero and the average is absent. | 0 | APPROVE | None |
| Unavailable provider and empty history | Use HTTP 503 and `settled_statuses: []`. | SKIPPED | HOLD during preparation | None |
| Customer without history | Change customer to no-history and omit device | 0 | APPROVE | None |
| Non-payment event | Change type to refund | SKIPPED | PASS | None |

On a blocklist match both subsequent call guards are false.
When the provider is unavailable, the child Pipeline's own guard is false. Neither case runs the skipped resources,
but the reasons differ. The parent uses the child signal to select its own actions.

These failures stop evaluation before a business outcome can be returned.

- Passing the amount as a string or explicitly supplying `average_amount_cents: null`: `E_INPUT_SCHEMA`.
- Selecting the payment Pipeline with an amount of 0: `E_PIPELINE_SKIPPED`; the Registry does not reselect the fallback.
- A live HTTP 200 response missing a required assessment field raises `E_PROVIDER`.
- Missing lists, missing Feature data-source bindings, invalid references or import errors: errors as specified by the respective definitions.

## 7. Validation scope

Validate the [sources](../../spec/0.1/schema/authoring.json), [normalized
resources](../../spec/0.1/schema/language.json) and [request contract](../../spec/0.1/schema/input.json)
separately. The table gives expected outcomes for Codel 0.1. Runtime
verification requires a compatible compiler, engine and controlled
provider bindings.

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-19 | Correct the payment time source and missing score behavior. |
| 2026-12-18 | Link payment membership tests to the published List settings. |
| 2026-12-18 | Document payment preparation when the assessment fails. |
| 2026-12-18 | Show the direct payment type check in the velocity Rule. |
| 2026-12-18 | Identify the catalog resources backed by the two SQLite views. |
| 2026-12-17 | Document the two payment requests, SQLite Feature sources and expected decisions. |
