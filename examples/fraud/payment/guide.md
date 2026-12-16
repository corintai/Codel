# Payment fraud screening with Codel

The [Codel 0.1 example](../../../spec/0.1/overall.md) uses two requests. The first
prepares facts through Feature, List and Service bindings. The second applies
the payment policy to immutable facts. With the supplied data, the Ruleset
scores **50 locally**. The final decision is **`REVIEW`** with the internal
reason `PAYMENT_PATTERN_REVIEW` and the intent `OPEN_REVIEW`.

## 1. Two entry points

Resolve each entry separately with this directory as the policy root.
Both `online/registry.yaml` and `registry.yaml` declare `codel: "0.1"`
because each starts its own policy. Their imports inherit the selection.
Import paths start here, including paths inside `online/`.

| Registry | Input | Purpose |
|---|---|---|
| [online/registry.yaml](online/registry.yaml) | [request.json](request.json) | Validate against [online/input-schema.yaml](online/input-schema.yaml) and run [prepare_payment](online/prepare.yaml) with controlled providers. |
| [registry.yaml](registry.yaml) | [prepared-input.json](prepared-input.json) | Validate against [input-schema.yaml](input-schema.yaml), then select [payment](pipelines/payment.yaml) or [unhandled_event](pipelines/unhandled.yaml). |

Compare [online expectations](online/expected.json) and [decision expectations](expected.json) independently.

The host builds the second request by copying `type`, `amount_cents`,
`currency`, `customer` and the optional `device`. It adds `evidence` using
the mapping below. The preparation-only fields stay in the first request. Each request starts with empty `vars`. The
existing business field `evidence` remains part of the payload. The language
binds that object at `facts.evidence` without adding another wrapper.

## 2. Online preparation

[customer_risk](online/customer-risk.yaml) maps the assessment response
to `service.lookup`. A step guard calls `explain` only for an available
assessment with both score and reference. The response replaces
`vars.review_note`. The preparation result exposes only a Boolean
`explanation_present` for the host, outside the second request. The step passes `flow: "payment"` as text and
`amount_cents: ${facts.amount_cents}` as an integer. In the HTTP body,
`${amount_cents}` inserts that resolved parameter as a JSON number.
The Feature dimensions use `${facts.customer.id}` to preserve the
customer key. The row filter `currency == facts.currency` uses a bare
path inside its predicate.

[preparation_markers](online/markers.yaml) runs two unscored Rules in order.
The [blocklist Rule](online/blocked-email.yaml) checks email membership.
The [loyalty Rule](online/loyal-customer.yaml) checks the [Lists](online/lists.yaml)
and [Features](online/features.yaml). Each match writes a Boolean flag.
The selected row returns both flags as explicit Booleans via `results.set`,
alongside provider availability, score, payment count and any non-null
average. A missing flag means the Rule missed. A failed List lookup
aborts evaluation.

The [settled_payments group](online/features.yaml) defines the provider,
customer key, event timestamp and row filters once. Its two members count
payments and sum their amounts over the same hour. The average uses both
members by their Feature IDs. Both history queries bind the
string array `facts.settled_statuses`.
The sample includes only settled transactions. An empty array selects
no rows. The average formula shares the same count as the selected
response. The two null branches omit the average on both `HOLD` and `PASS`.

A successful assessment with absent or null availability or score
returns `HOLD` with `INCOMPLETE_ASSESSMENT` and no prepared values.
Stop there. Do not construct a second request. A missing reference skips
only the explanation. A stored null trust score confers no loyalty credit.

A complete unsuccessful HTTP response can use the configured fallback.
Preparation then returns `HOLD`. The host still supplies availability to
the payment decision, which determines whether this provider is required.
A transport failure has no such fallback.

## 3. Combining risk without Pipeline scores

1. The direct [blocklist Rule](rules/blocked-email.yaml) exposes `matched`.
   A hit prevents both remaining calls and causes an explicit decline.
2. The Router sends requests requiring a provider to `identity_check`.
   The default goes straight to `risk_check`. The decision tests
   `facts.evidence.provider_required` before reading `results.identity_check`
   because the bypass creates no result. If required, the [identity child](pipelines/identity-review.yaml) checks
   provider availability. Its [Rule](rules/provider-risk.yaml) marks
   `vars.provider_high` at a provider score of 70 or more. The child returns
   a review signal on a match. A skipped child writes nothing.
3. [payment_risk](rulesets/payment-risk.yaml) runs four Rules in `ALL` mode.
   [Velocity](rules/payment-velocity.yaml) adds 50 and [device](rules/device-pattern.yaml)
   adds 25. Each hit also writes its flag. [Provider points](rules/provider-points.yaml)
   add 40 once when the child marked high risk.
   [Loyalty](rules/loyalty-credit.yaml) deducts 20 only for a loyal customer
   without high provider risk and without both payment hits. The two hits
   together reach 75, so loyalty cannot reverse that decline. Revisit this
   guard if weights or thresholds change.
4. The conclusion selects `DECLINE` at 70, `REVIEW` at 40 and `APPROVE` below.
   The parent checks blocklist and missing required provider data first,
   then the decline signal, provider review and payment review, in order.
   It checks completion before reading guarded signals. A child intent
   such as `CHILD_REVIEW_HINT` stays local.

## 4. Fixed Input Facts and Host Mapping

The example host supplies the following synthetic data to make results reproducible:

- `payment_history`: The regular customer `customer/001` and trusted customer `trusted/001` each have three
  settled USD transactions for 60000, 80000 and 100000 cents, all ten minutes before the request cutoff;
  their accounts were opened approximately 400 days ago. Transactions in other currencies, unsettled
  transactions, transactions outside the window and future transactions are excluded from this example's one-hour window.
- `customer_profiles`: Both customers have a numeric `customer_trust_score` of 90; missing customers use an explicit fallback of 0.
- `blocked_emails` contains `blocked@example.test`; `trusted_customers` contains only `trusted/001`.
- The normal assess response is `{"risk":{"score":20},"available":true,"reference":"assessment/001"}`.
  The normal explain response includes `explanation: "Synthetic provider explanation"`.
- The host supplies the request ID, score limit, review note and accepted statuses in the [preparation request](request.json).
  Bind `customer_risk` to a controlled HTTP endpoint with the prefix `/v1`.

This yields count = 3, sum = 240000, average = 80000, account_age_days = 400 and trust_score = 90.
The regular customer in the original request is not on the trusted list and therefore does not qualify for a loyalty deduction.

The host applies the following explicit mapping to produce [prepared-input.json](prepared-input.json):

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
| Missing assessment field | HTTP 200 returns only `{"available":false}` | SKIPPED | HOLD during preparation | None |
| Missing reference | The normal available response omits `reference`. Skip explanation and return `explanation_present: false`. | 50 | REVIEW | OPEN_REVIEW |
| Provider unavailable | assess returns a complete HTTP 503 response, using the explicit fallback | 50 | HOLD | REQUEST_IDENTITY_CHECK |
| Loyalty cannot reverse a decline | Trusted customer with emulator-42 | 75 | DECLINE | BLOCK_PAYMENT |
| Loyalty cannot reverse provider review | Trusted customer, amount 50000 and provider score 70 | 40 | REVIEW | OPEN_REVIEW |
| Missing device | Omit the entire optional device object | 50 | REVIEW | OPEN_REVIEW |
| Empty status filter | Supply `settled_statuses: []`. Count is zero and the average is absent. | 0 | APPROVE | None |
| Unavailable provider and empty history | Use HTTP 503 and `settled_statuses: []`. The preparation returns `HOLD` without an average. | 0 | HOLD | REQUEST_IDENTITY_CHECK |
| Customer without history | Change customer to no-history and omit device | 0 | APPROVE | None |
| Non-payment event | Change type to refund | SKIPPED | PASS | None |

On a blocklist match both subsequent call guards are false.
When the provider is unavailable, the child Pipeline's own guard is false. Neither case runs the skipped resources,
but the reasons differ. `CHILD_REVIEW_HINT` is the child Pipeline's action intent; the parent does not automatically
include it in the final actions.

These failures stop evaluation before a business outcome can be returned.

- Passing the amount as a string or explicitly supplying `average_amount_cents: null`: `E_INPUT_SCHEMA`.
- Selecting the payment Pipeline with an amount of 0: `E_PIPELINE_SKIPPED`; the Registry does not reselect the fallback.
- Service connection failure, incomplete transport or timeout: an execution error; HTTP fallback does not cover these errors.
- Missing lists, missing Feature data-source bindings, invalid references or import errors: errors as specified by the respective definitions.

## 7. Validation scope

Validate the [sources](../../../spec/0.1/schema/authoring.json), [normalized
resources](../../../spec/0.1/schema/language.json) and [request contract](../../../spec/0.1/schema/input.json)
separately. The table gives expected outcomes for Codel 0.1. Runtime
verification requires a compatible compiler, engine and controlled
provider bindings.
