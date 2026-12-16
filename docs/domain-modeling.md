# Domain modeling with Codel

## Audience

Policy authors and developers integrating decision results into an application.

## Feature Overview

Start with one business decision. Identify what the [host](../README.md#running-codel-policies)
can verify, what the policy should decide and who will act on the result.
The six terms below describe business requirements. They introduce no Codel
keywords, resource types or automatic checks.

### From a business question to a policy

| Concept | Question | How the example answers it |
|---|---|---|
| Authorization | May this user read this document? | [Document access](../examples/security/resource-access/rulesets/document-access.yaml) checks the read grant, project boundary and restrictions on confidential documents. |
| Delegation | May an agent grant part of its authority to another agent? | [Delegation bounds](../examples/agent-governance/delegation/rulesets/delegation-bounds.yaml) checks the verified chain, permission to delegate, scope, lifetime and depth. |
| Obligation | What must happen before the operation can proceed? | [Data export](../examples/security/data-export/pipelines/data-export.yaml) returns `REVIEW` and requests the next missing approval. The host obtains it and submits updated facts. |
| Constraint | What limit applies even after approval? | [Purchase limits](../examples/agent-governance/purchase-budget/rules/budget-exceeded.yaml) subtracts both spent and reserved funds from the budget. Confirmation cannot override the limit. |
| Evidence | What proves that a requirement was met for this exact request? | [Transfer verification](../examples/fraud/transfer-verification/pipelines/transfer-verification.yaml) reads a verification state that the host has checked against the sender, recipient and amount. |
| Provenance | Where did the data come from, and what happened to it? | [External email](../examples/agent-governance/data-transfer/pipelines/data-transfer.yaml) checks the original source classification separately from the scan of the final message. |

A policy reads verified inputs through `facts.*`. Rules can store intermediate
calculations in `vars.*`. A Ruleset returns a signal, and a Pipeline selects
the final [decision results](../spec/0.1/pipeline.md#33-decision-rows-and-action-intents).
The host handles the returned intents. The thresholds and workflows below
belong to the examples.

## Steps

### Define the checks required for approval

For every path to `APPROVE`, check that each mandatory assessment
completed with an acceptable result. For a required `VETO` Ruleset,
check for `PASS`. A skipped call gives no clearance. Use the
[local signals](../spec/0.1/pipeline.md#31-combining-signals) when
selecting the final decision.

### A delegated purchase

The [sample request](../examples/agent-governance/purchase-budget/registry.yaml) asks to
spend CNY 1,500. The budget is CNY 5,000, of which CNY 3,200 has been spent
and CNY 300 reserved for other purchases. Exactly CNY 1,500 remains.
The policy uses integer cents.

1. **Check authority.** The host verifies the purchaser's rights and the
   delegation for this task. It supplies `facts.scope_valid`. If the scope
   is invalid, the [veto Ruleset](../examples/agent-governance/purchase-budget/rulesets/purchase-limits.yaml)
   signals `DECLINE` and the Pipeline declines.
2. **Check the limit.** The amount fits exactly. One cent more would trigger
   the budget veto, even with confirmation.
3. **Request confirmation.** The amount exceeds CNY 1,000. Without confirmation,
   the [Pipeline](../examples/agent-governance/purchase-budget/pipelines/purchase-budget.yaml)
   returns `HOLD` and `REQUEST_USER_CONFIRMATION`. The host pauses the purchase.
4. **Verify the response.** The host checks that the confirmation covers the
   principal, delegation, payee, amount and other operation arguments,
   and that it has not expired. A change to the payee or amount invalidates
   the previous confirmation. The host rechecks authority and submits fresh facts.
5. **Reserve once.** With valid confirmation and enough remaining budget, the
   policy returns `APPROVE` and `RESERVE_BUDGET`. The host checks the latest
   balance and reserves funds atomically. Retrying the same request must not
   create a second reservation.

The requirement to confirm is an **obligation**. The verified confirmation
is **evidence**. The available balance is a **constraint**. The policy can
enforce all three through ordinary conditions and ordered decision rows.

## Inputs and Outputs

Agree with providers on units, conversions and rounding before evaluation.
Use integer minor units for amounts and basis points for rates. For example,
CNY 1,500 is 150000 cents and 7% is 700 basis points. Codel checks
[numeric types](../spec/0.1/context.md#numeric-values) but cannot detect a
rate supplied in the wrong unit.

The purchase policy reads the verified scope, amounts in cents and confirmation
state. A budget violation produces `DECLINE`. A missing required confirmation
produces `HOLD`. An eligible purchase produces `APPROVE` with a reservation
intent. The host records the actual reservation.

## FAQ

- **Can verification override a risk limit?** At a fraud probability of 0.82, the
  [transfer example](../examples/fraud/transfer-verification/registry.yaml) returns
  `HOLD` and `REQUEST_VERIFICATION` for `not_requested`. For the same
  transfer, `verified` allows approval, `mismatch` declines and `unavailable`
  routes to review. At 0.95 or above, even a verified transfer declines.
- **Does a clean scan clear a confidential summary?** In the [email example](../examples/agent-governance/data-transfer/registry.yaml),
  the host tracks source labels through summarization and agent handoffs.
  A clean scan and user confirmation still leave a confidential summary on
  `HOLD` until the host verifies release approval for the final payload and
  recipients. A change to either requires fresh verification.

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-16 | Explain mandatory checks on approval paths and units for amounts and rates. |
| 2026-12-15 | Align the language references with Codel 0.1. |
| 2026-12-14 | Connect the modeling guide to the policy examples and language reference. |
