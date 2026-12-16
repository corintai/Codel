# Codel policy examples

Explore 23 scenarios written for [Codel 0.1](../spec/0.1/overall.md).
For a first example, [trace a rate quote](../docs/getting-started.md) from
request facts to the selected decision.

Risk and Fraud answer different questions. For a loan application, check identity
fraud first, then assess affordability and exposure. Passing identity checks alone
cannot establish that the applicant can repay the loan. These areas organize
examples and templates. They do not change resource types or execution semantics.

The [domain modeling guide](../docs/domain-modeling.md) shows how to express
business requirements with these resources and which checks belong to the host.
Each scenario has its own Registry. Follow its imports to the Pipeline,
Ruleset and Rules. The thresholds are synthetic.

Each request file contains the business object passed to the SDK. Its fields
are available as `facts.*`. The [document access request](security/resource-access/request.json)
uses `action` to select a Pipeline. The [tool request](agent-governance/tool-call/request.json)
needs no routing field. Its Pipeline evaluates the tool against the verified permissions.

## Examples with external providers

Ten scenarios include a second, self-contained policy under `connected/`.
Compare its input schema with the one in the parent directory. For example,
the basic login policy receives a failure count. The connected policy receives
a user ID and computes the count from timestamped attempts. The thresholds
and outcomes illustrate different policy choices across variants.

| Connected entry | Resources | Experiment |
|---|---|---|
| [Credit admission](risk/credit-admission/connected/registry.yaml) | List, Model | An active default skips prediction. A mistyped prediction fails evaluation. |
| [Credit limit](risk/credit-limit/connected/registry.yaml) | Service, parallel, Table | Fetch income and credit in parallel. Lower income by one cent to select the next [offer band](risk/credit-limit/connected/limits.yaml). |
| [Exposure control](risk/exposure-control/connected/registry.yaml) | Feature | Combine a balance lookup and a filtered sum. An empty reservation set contributes zero. A missing balance puts the request on hold. |
| [Account takeover](fraud/account-takeover/connected/registry.yaml) | List, Feature, Ruleset | Block a known device before querying history. Advance the clock one second to move a failure outside the ten-minute window. |
| [Fraud ring](fraud/fraud-ring/connected/registry.yaml) | Graph, List, Feature | Compare two hops of account links, a shared payout instrument and distinct devices. Incomplete coverage prevents approval. |
| [Transfer verification](fraud/transfer-verification/connected/registry.yaml) | Model, Service | Only probabilities in `[0.80, 0.95)` trigger the POST. Simulate a timeout or a missing verification status. |
| [Resource access](security/resource-access/connected/registry.yaml) | Service, List | A project mismatch skips the directory. A confidential document requires both a read grant and administrator membership. |
| [Data export](security/data-export/connected/registry.yaml) | List, Service | Inspect the entire export before considering approvals. A truncated scan requires a rescan. |
| [Prompt injection](agent-governance/prompt-injection/connected/registry.yaml) | List, Service, Model | Check the source and scan coverage before running inference. Even a low-risk result permits data extraction only. |
| [Purchase budget](agent-governance/purchase-budget/connected/registry.yaml) | List, State | Reserve the exact remaining budget. Compare pending confirmation, a one-cent excess and a revision conflict. |

### Run the examples locally

From the repository root, compile one policy and run the SDK example suite.

```sh
cargo run --locked -p codel-cli -- compile --policy examples/risk/credit-limit/connected
cargo test --locked -p codel --test scenarios
```

The [SDK test](../packages/codel-sdk-rust/tests/scenarios.rs) supplies mock
providers and checks the decision, provider calls and replay for each case.
The CLI can compile these policies. The SDK test supplies the bindings needed
to execute them. No live service, credentials or external writes are required.

1. Start with `request.json` and `expected.json` in a connected directory.
2. Open `fixtures.json`. Its `responses` map supplies synthetic provider replies.
   Keys identify the call, for example `service.records.income`, `lookup.outstanding`
   or `feature.pending`. A reply such as `{"error":"E_TIMEOUT"}` simulates a failure.
3. Each row in `cases` starts from the original request and responses. It may
   replace individual top-level facts, whole provider replies or `as_of`
   (Unix seconds, default `1767225600`, 2026-01-01 00:00 UTC).
   Set either `expected` for a decision or `error` for a diagnostic.
4. Check `calls` in recorded order, including skipped work via an empty list.
   Parallel replies follow declaration order. Optional `check_args` assertions
   verify selected request fields. The [budget fixtures](agent-governance/purchase-budget/connected/fixtures.json)
   simulate a commit conflict. A successful reservation is checked against
   `state_after`. The host must deduplicate real purchases before reserving funds.

For example, in the [transfer cases](fraud/transfer-verification/connected/fixtures.json)
change the model probability from `0.80` to `0.79`. Both can approve, but
only the first needs a verification request. A change in calls can matter
even when the final outcome stays the same.

## Risk management

How much financial exposure is acceptable?

| Entry point | What to compare |
|---|---|
| [Credit admission](risk/credit-admission/registry.yaml) | Debt service at 40% passes, above 40% requires review, and above 50% declines. An active default overrides the ratio. |
| [Credit scoring](risk/credit-scoring/registry.yaml) | Two late payments and 80% utilization give 80 risk points and decline. At 79.99% the same case scores 45 and goes to review. |
| [Credit limit](risk/credit-limit/registry.yaml) | A credit score of 700 qualifies for the upper tier. An overdue balance blocks both tiers. |
| [Risk pricing](risk/risk-pricing/registry.yaml) | An unscored `ALL` Ruleset sets a base quote and applies one term premium. Grade B at 24 months returns 650 basis points in `results.set.rate_bps`. |
| [Exposure control](risk/exposure-control/registry.yaml) | Include pending reservations. Review starts at 90% utilization. Exceeding the limit declines. |
| [Overdue management](risk/overdue-management/registry.yaml) | At 30 days past due, open a servicing review. A disputed balance suspends automated outreach. |

The scoring example assigns more risk points for adverse indicators. The limit
example uses a separate credit score where a higher value qualifies for a higher
limit. Do not pass one score directly to the other policy.

## Fraud prevention

Can the identity, activity or transaction be trusted?

| Entry point | What to compare |
|---|---|
| [Account takeover](fraud/account-takeover/registry.yaml) | A new device and five recent failures score 70 and trigger review. A confirmed fraud link alone scores 100 and declines. |
| [Payment](fraud/payment/registry.yaml) | The [full walkthrough](fraud/payment/guide.md) combines online facts and an imported policy. The Ruleset scores 50 locally. The Pipeline returns `REVIEW` with `OPEN_REVIEW`. |
| [Transfer verification](fraud/transfer-verification/registry.yaml) | At a model probability of 0.80, request verification. At 0.95, decline even with verified identity. |
| [Promotion abuse](fraud/promotion-abuse/registry.yaml) | Three accounts sharing a device trigger review. A repeat claim for the same campaign declines. |
| [Identity fraud](fraud/identity-fraud/registry.yaml) | Missing verification service results require review. A confirmed mismatch or revocation declines. |
| [Fraud ring](fraud/fraud-ring/registry.yaml) | At 90 points or more, decline even if graph coverage is incomplete. Below 90, incomplete coverage requires review. Compare the [90-point and zero-point cases](fraud/fraud-ring/cases.json). |

## Security

May this principal perform the requested operation on this resource?

| Entry point | What to compare |
|---|---|
| [Resource access](security/resource-access/registry.yaml) | A security administrator still needs the correct project and a document grant. |
| [Data export](security/data-export/registry.yaml) | Re-evaluate after each required approval. No approval overrides the hard record limit. |
| [Privileged operation](security/privileged-operation/registry.yaml) | An independent approver and a current grant are mandatory. Authentication aged 300 seconds requires a fresh challenge. |
| [Data protection](security/data-protection/registry.yaml) | Mask personal data and inspect the final response again. A secret or incomplete scan blocks delivery. |

## Agent governance

Does this exact action fit the delegated task, budget and data boundaries?

| Entry point | What to compare |
|---|---|
| [Tool call](agent-governance/tool-call/registry.yaml) | A user confirmation cannot expand the delegated scope. |
| [Purchase budget](agent-governance/purchase-budget/registry.yaml) | A purchase at the remaining limit can proceed after confirmation. One cent more is denied. |
| [Data transfer](agent-governance/data-transfer/registry.yaml) | A clean scan of a summary cannot release a confidential source. |
| [Delegation](agent-governance/delegation/registry.yaml) | A child grant cannot broaden the scope, outlive its parent or add a third delegation hop. |
| [Prompt injection](agent-governance/prompt-injection/registry.yaml) | Suspicious material is isolated for review. Even accepted text can only be used as untrusted data. |
| [Knowledge ingestion](agent-governance/knowledge-ingestion/registry.yaml) | Incomplete scan or Graph coverage requires review. The third flag since the last clean submission triggers a decline. A clean submission resets State. |
| [Task boundary](agent-governance/task-boundary/registry.yaml) | Drafting a report is in scope. Emailing it is denied. An eligible step pauses when the task exhausts its budget. |

### Knowledge ingestion across requests

The [Pipeline](agent-governance/knowledge-ingestion/pipelines/ingest.yaml)
calls the [inspection Service](agent-governance/knowledge-ingestion/services/document.yaml)
and [Graph](agent-governance/knowledge-ingestion/graphs/authors.yaml) coverage.
With complete coverage, the [Rule](agent-governance/knowledge-ingestion/rules/flagged.yaml)
consults the [Model](agent-governance/knowledge-ingestion/models/submission.yaml)
only after the detector misses and fewer than two blocked accounts are linked.
Use the [input schema](agent-governance/knowledge-ingestion/input-schema.yaml)
and an initially absent [State](agent-governance/knowledge-ingestion/states/strikes.yaml)
for one author. Each row below follows the previous request.

| Request | Provider observations | Outcome | Stored strikes |
|---|---|---|---|
| A | Complete coverage, detector hit | `REVIEW` | 1 |
| B | Complete coverage, detector miss, two linked accounts | `REVIEW` | 2 |
| C | Incomplete inspection | `REVIEW` | 2 |
| D | Complete coverage, detector miss, one linked account, model flags | `DECLINE` | 3 |
| D again | Host detects duplicate delivery before evaluation | No new decision | 3 |
| E | Complete coverage, detector miss, no linked accounts, model clears | `APPROVE` | 0 |

## Checking a scenario

The [payment project](fraud/payment/guide.md) includes a prepared
request schema and a separate online preparation Registry. Resolve each
Registry independently. Each Registry declares `codel: "0.1"` once. Its
Pipelines, Rulesets, Rules and external resources inherit that version.
For all 34 Registry entries across the 23 scenarios, check the [source](../spec/0.1/schema/authoring.json),
follow imports from the scenario root, and check each normalized resource.
Schema checks alone cannot establish expression safety or runtime results.

Each Registry has an adjacent `input-schema.yaml` and `expected.json`.
Use `request.json` from the scenario directory. For payment the online
Registry uses that request and the decision Registry uses `prepared-input.json`.
These JSON files are fixtures outside the policy import graph. In
[additional cases](fraud/fraud-ring/cases.json), each `request` is a complete
input and its `expected` object uses the same checks as `expected.json`.

- Compare the entry decision's `outcome`, ordered `reasons` (both `code` and
  `visibility`), ordered `actions` and the exact keys and values of `set`.
  For comparison, omitted lists count as empty and an omitted `set` as an
  empty map. Check reasons inside the trusted boundary before public filtering.
- If present, `state_after` maps State IDs to expected stored values at the
  request's resolved keys. Read them from the test provider after commit.
  This assertion belongs only to the fixture. Keep it out of Pipeline results.

For knowledge ingestion start the sample request with two strikes,
complete coverage, no content hit, one linked account and a flagged
prediction. For request D above, [the fixture](agent-governance/knowledge-ingestion/expected.json)
expects a decline and three stored strikes for `author_42`. For payment use the
[fixed provider data](fraud/payment/guide.md#4-fixed-input-facts-and-host-mapping).

The host selects the appropriate policy and normalizes business units.
Use strings for identifiers, classifications and verification states, booleans for
verified claims, and nonnegative whole numbers for counts, credit scores and cents.
Use probabilities from 0 to 1 and 100 basis points per percentage point. The host must reject untrusted
claims and missing required facts. Represent a service outage explicitly where
the policy defines that outcome, as in `verification: unavailable`.
A request that matches no Registry entry produces `E_NO_PIPELINE_MATCH`. The tool-call policy routes every valid request and explicitly declines unlisted tools. In these examples only a final
`APPROVE` permits the host to proceed within the original scope. On `REVIEW` or
`HOLD`, suspend the operation and re-evaluate with updated facts. On `DECLINE` or
any error, do not act. A local veto `PASS` never grants permission by itself.
