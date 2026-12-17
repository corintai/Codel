# Codel policy examples

Explore four business domains written for [Codel 0.1](../spec/0.1/overall.md).
For a first example, [trace a rate quote](getting-started.md) from
request facts to the selected decision.

Risk and Fraud answer different questions. For a loan application, check identity
fraud first, then assess affordability and exposure. Passing identity checks alone
cannot establish that the applicant can repay the loan. These areas organize
examples and templates. They do not change resource types or execution semantics.

The [domain modeling guide](domain-modeling.md) shows how to express
business requirements with these resources and which checks belong to the host.
Each domain has one Registry and one input contract. Each request supplies
`operation` and the facts its route requires. The Registry checks their
presence before selecting a Pipeline. For example, [document access](../examples/test/security/resource-access/request.json)
uses `document.read` and [tool authorization](../examples/test/agent-governance/tool-call/request.json)
uses `tool.authorize`. All thresholds and provider replies are synthetic.

## One policy with file and database bindings

The [device policy](../packages/codel-sdk-python/examples/runtime-home/policy/registry.yaml) reviews devices found
in a List. Run these commands from the checkout root with a matching CLI.
Use a temporary home so the example leaves your personal bindings alone.

```sh
p=packages/codel-sdk-python/examples/runtime-home/policy
home=$(mktemp -d)
cp packages/codel-sdk-python/examples/runtime-home/config/bindings.yaml "$home/"
codel catalog refresh --home "$home"
codel catalog describe flagged_devices --home "$home"
codel compile -p "$p" --catalog "$home/catalog.json"
codel test -p "$p" --catalog "$home/catalog.json"
codel execute -p "$p" --home "$home"
```

Expect two passing fixture cases and a live `REVIEW` for `device-7`.
The [bindings](../packages/codel-sdk-python/examples/runtime-home/config/bindings.yaml) are separate from the
policy. The generated catalog lists the logical asset ID and capability without
revealing which devices belong to the List.

The [Decision-style application](../packages/codel-sdk-python/examples/runtime-home/decision.py) reads trusted
bindings from an in-memory SQLite database and passes each JSON object
directly to the SDK. It tests two tenants, rejects an invalid update and
keeps the first request pinned while activating a new list. It prints the
host revision and public catalog without creating configuration files.

```sh
cargo build --locked -p codel-ffi
ext=so
if [ "$(uname)" = Darwin ]; then ext=dylib; fi
CODEL_LIBRARY="$PWD/target/debug/libcodel_ffi.$ext" PYTHONPATH=packages/codel-sdk-python \
  python3 -B packages/codel-sdk-python/examples/runtime-home/decision.py
```

## Domain policies

Keep the same domain name across the three directories.

- [policies](../examples/policies/) contains only policy sources. Point Decision's
  `repo3/corint` symlink here. Decision loads `repo3/corint/<domain>`.
- [config](../examples/config/) contains `<domain>/bindings.yaml`. The example
  launcher selects each file explicitly. A host can also supply bindings from a database.
- [test](../examples/test/) contains the local runner, mock providers, Studio
  presets in `<domain>/cases.json` and offline requests, expectations and fixtures.

Decision Studio shows `catalog.yaml` alongside `registry.yaml`. It renders
the Runtime contract as a read-only virtual file and keeps the policy
directory unchanged. The tree also includes a masked `bindings.yaml` for
review. Use system settings to manage the local file under `config/`.

In `corint/risk`, open `features/balances.yaml`. Command-click or Ctrl-click
`reservations` in `from` to highlight this entry in `catalog.yaml`.

```yaml
- id: reservations
  type: feature
  capabilities: [feature.lookup, feature.aggregate, feature.temporal]
```

The [`pending` Feature](../examples/policies/risk/features/balances.yaml)
uses `feature.aggregate` on the shared source `reservations`. In the
simulator's read-only view, click the name directly. Click the highlighted
ID to find it under `datasets` in [the Risk bindings](../examples/config/risk/bindings.yaml).

To inspect an Action with two subscribers, follow `to: open_manual_review` in
[the fraud actions](../examples/policies/fraud/actions/verification.yaml)
and switch between the two binding locations. The host determines which
configured capabilities are available at execution time.

The four Registries route 38 operations, including all 23 focused scenarios
described below. Payment uses two operations. Keep the units for each operation
when changing a request. For example, `credit.rate` takes a grade and a term
in months. `credit.quote` takes a subject and income in yuan.

| Registry | Operations | Bindings | Local / total cases |
|---|---:|---|---:|
| [Risk](../examples/policies/risk/registry.yaml) | 11 | [Risk bindings](../examples/config/risk/bindings.yaml) | [27 / 30](../examples/test/risk/cases.json) |
| [Fraud](../examples/policies/fraud/registry.yaml) | 13 | [Fraud bindings](../examples/config/fraud/bindings.yaml) | [29 / 34](../examples/test/fraud/cases.json) |
| [Security](../examples/policies/security/registry.yaml) | 5 | [Security bindings](../examples/config/security/bindings.yaml) | [8 / 8](../examples/test/security/cases.json) |
| [Agent governance](../examples/policies/agent-governance/registry.yaml) | 9 | [Agent bindings](../examples/config/agent-governance/bindings.yaml) | [15 / 15](../examples/test/agent-governance/cases.json) |

From the checkout root, run [the shared runner](../examples/test/run.py) with Python 3 and
a matching `codel` CLI. It uses `CODEL_BIN`, then `target/debug/codel`,
then `codel` on your path.

```sh
python3 -B examples/test/run.py test
python3 -B examples/test/run.py test -p fraud
python3 -B examples/test/run.py explain -p risk
```

Each run [seeds temporary SQLite databases](../examples/test/mock.py) and
starts a loopback HTTP server for Service and Model calls. The local Risk
and Fraud Features read from `scenario_db` at `CORINT_SCENARIO_DB`. For
example, [exposure control](../examples/policies/risk/features/balances.yaml)
reads the balance by `account_id` and sums pending reservations in SQLite.
The [payment example](guides/payment.md) reads customer and payment snapshots
from the same database.

The 79 local cases include successive reservations against the same quota.
Actions appear in the result without delivery. To run all 87
cases with disposable PostgreSQL, MySQL and RisingWave instances, install
Docker and `psql` and run `python3 -B tests/runtime/example_databases.py`.
The runner ignores external database URLs unless you pass `--external`.

Offline fixtures can seed a different initial State. The purchase fixture
provides an existing budget and the ingestion fixture starts with two strikes.
With an empty local store the corresponding presets decline the purchase and
send the first flagged submission for review. Studio shows 82 presets and
omits the five marked `testOnly`. The eight database presets require the
corresponding external services.

## Bind a file from object storage

The four domains run without cloud credentials. To use a remote List
in your own deployment, use `from: watch` and publish that asset with a binding
like this one. The object must contain a JSON array of entries.

```yaml
provider:
  - id: watch_store
    type: file
    driver: json
    path: s3://risk-data/watch.json
    lists: [watch]
```

Set `AWS_REGION` and grant the host read access to that object. For a local
copy, change `path` to `watch.json` next to the bindings file. See
[file locations](../packages/codel-runtime/README.md#file-locations) for
other backends and the [executable example](../tests/runtime/files.py) for
a local object storage fixture.

## Kafka, Webhook and SMS delivery

In Decision, choose `corint / agent-governance` and **模型预警**. The
[agent pipeline](../examples/policies/agent-governance/pipelines/agent.yaml) returns `REVIEW`
at a risk score of 0.91. Open [the Action declarations](../examples/policies/agent-governance/actions/decisions.yaml)
to see the two intents and [the delivery configuration](../examples/config/agent-governance/bindings.yaml)
to see their three destinations. The Web simulator only returns the intents.
In `bindings.yaml`, look for `request_human_confirmation` in `destinations` on
`review_event` and `review_webhook`. The notification route selects
`sms_gateway`. The quota store uses `sql` with `driver: sqlite`.
The classifier and webhook both use `http`. The Model and Action references
select their respective request bodies. The review topic uses `mq` with
`driver: kafka`. See the [binding contract](../packages/codel-runtime/README.md#binding-contract). An Action without `to` only returns an intent.

| Destination | Action | Data sent in `params` |
|---|---|---|
| Kafka topic `agent.disclosure.review` | `REQUEST_HUMAN_CONFIRMATION` | Agent ID, tool and risk score |
| Webhook `POST /webhooks/review` | `REQUEST_HUMAN_CONFIRMATION` | Agent ID, tool and review queue |
| SMS gateway `POST /v1/sms` | `NOTIFY_REVIEWER` | On-call group and template ID |

Preview all three messages offline with the [sample request](../examples/test/agent-governance/actions/review.json)
and [provider replies](../examples/test/agent-governance/actions/review-fixture.json). No destinations are contacted.

```sh
p=examples/policies/agent-governance
codel execute -p "$p" --facts "$PWD/examples/test/agent-governance/actions/review.json" \
  --fixture "examples/test/agent-governance/actions/review-fixture.json" \
  --action-mode SIMULATE --bindings "examples/config/agent-governance/bindings.yaml"
```

### Deliver locally without Decision

Use Docker and Python 3 for a self-contained run. The script starts temporary
loopback providers, then calls the Codel CLI with the same `bindings.yaml`
used for the offline preview. No config generation or Decision server is needed.

```sh
cargo build --locked -p codel-cli
python3 -B tests/runtime/agent_actions.py
```

The [exercise](../tests/runtime/agent_actions.py) starts a disposable Kafka
broker and local HTTP receivers. It prints the three envelopes and verifies
that a lost SMS acknowledgment causes only the SMS request to be retried.
The gateway accepts one notification and sends no real SMS. See the
[delivery and recovery walkthrough](domains/actions/design.md#agent-review-delivery)
for the gateway contract and retry keys. A second scenario reserves quota
and verifies that submitting the same decision twice increments State once
and appends one Kafka record.

### Dispatch directly with Codel

A live dispatch contacts real providers. Set the following variables to
trusted test services before running the command. The SDK and CLI use
the same [bindings](../examples/config/agent-governance/bindings.yaml).

| Variable | Value |
|---|---|
| `CORINT_SCENARIO_QUOTA` | Writable SQLite file for the quota State |
| `CORINT_SCENARIO_CHECKS` | HTTP base URL for `/grants` and `/inspect` |
| `CORINT_SCENARIO_CLASSIFIER` | Model provider URL for revision `demo-v1` |
| `CODEL_AGENT_KAFKA` | Bootstrap host and port for a trusted plaintext Kafka broker |
| `CODEL_AGENT_WEBHOOK` | Review service base URL, excluding `/webhooks/review` |
| `CODEL_AGENT_SMS` | SMS gateway base URL, excluding `/v1/sms` |

Create partition 0 for `agent.disclosure.review`, `agent.tool.events` and
`agent.quota.events`. Set `CODEL_JOURNAL` to a persistent SQLite file in a
private directory, separate from the State database. Choose a unique `request_id`
for each logical execution. Retain the original value for recovery. For an
HTTP retry, the host must recover the saved ID before dispatching again.

```sh
p=examples/policies/agent-governance
request_id=agent-review-17
codel execute -p "$p" --facts "$PWD/examples/test/agent-governance/actions/review.json" --as-of 1767225600 \
  --action-mode DISPATCH --bindings "examples/config/agent-governance/bindings.yaml" \
  --request-id "$request_id" --journal "${CODEL_JOURNAL:?set a journal path}"
codel action-status --journal "$CODEL_JOURNAL" --request-id "$request_id"
```

If the decision is committed and some deliveries are outstanding, restore
the affected providers and resume with the original journal and ID.

```sh
codel recover-actions --bindings "examples/config/agent-governance/bindings.yaml" \
  --journal "$CODEL_JOURNAL" --request-id "$request_id"
```

## Examples with external providers

Keep request data in `facts` and
declare dependencies where the policy uses them. The following examples
supply synthetic responses in `fixtures.json`. Live deployments bind the
same declarations to trusted providers.

| Entry point | Resources | Experiment |
|---|---|---|
| [Credit admission](../examples/policies/risk/pipelines/credit-admission.yaml) · [`loan.apply`](../examples/test/risk/credit-admission/request.json) | List, Model | An active default skips prediction. A mistyped prediction fails evaluation. |
| [Credit limit](../examples/policies/risk/pipelines/credit-limit.yaml) · [`credit_limit_request`](../examples/test/risk/credit-limit/request.json) | Service, parallel, Table | Fetch income and credit in parallel. Use `min` to cap the offer at the requested amount. Lower income by one cent to select the next [offer band](../examples/policies/risk/tables/limit_cents_bands.yaml). |
| [Exposure control](../examples/policies/risk/pipelines/exposure-control.yaml) · [`exposure.reserve`](../examples/test/risk/exposure-control/request.json) | Feature | Combine a balance lookup and a filtered sum. An empty reservation set contributes zero. A missing balance puts the request on hold. |
| [Account takeover](../examples/policies/fraud/pipelines/account-takeover.yaml) · [`login`](../examples/test/fraud/account-takeover/request.json) | List, Feature, Ruleset | Block a known device before querying history. Advance the clock one second to move a failure outside the ten-minute window. |
| [Fraud ring](../examples/policies/fraud/pipelines/fraud-ring.yaml) · [`payout.screen`](../examples/test/fraud/fraud-ring/request.json) | Graph, List, Feature | Compare two hops of account links, a shared payout instrument and distinct devices. Incomplete coverage prevents approval. |
| [Transfer verification](../examples/policies/fraud/pipelines/transfer-verification.yaml) · [`transfer.submit`](../examples/test/fraud/transfer-verification/request.json) | Model, Service | Only probabilities in `[0.80, 0.95)` trigger the POST. Simulate a timeout or a missing verification status. |
| [Resource access](../examples/policies/security/pipelines/resource-access.yaml) · [`document.read`](../examples/test/security/resource-access/request.json) | Service, List | A project mismatch skips the directory. A confidential document requires both a read grant and administrator membership. |
| [Data export](../examples/policies/security/pipelines/data-export.yaml) · [`customer.export`](../examples/test/security/data-export/request.json) | List, Service | Inspect the entire export before considering approvals. A truncated scan requires a rescan. |
| [Prompt injection](../examples/policies/agent-governance/pipelines/prompt-injection.yaml) · [`context.ingest`](../examples/test/agent-governance/prompt-injection/request.json) | List, Service, Model | Check the source and scan coverage before running inference. Even a low-risk result permits data extraction only. |
| [Purchase budget](../examples/policies/agent-governance/pipelines/purchase-budget.yaml) · [`purchase.submit`](../examples/test/agent-governance/purchase-budget/request.json) | List, State | Reserve the exact remaining budget. Compare pending confirmation, a one-cent excess and a revision conflict. |
| [Knowledge ingestion](../examples/policies/agent-governance/pipelines/ingest.yaml) · [`knowledge.ingest`](../examples/test/agent-governance/knowledge-ingestion/request.json) | Graph, Model, Service, State | Compare the third flag with a clean submission that clears the counter. |

### Run the examples locally

Run these commands from the checkout root with a CLI built from this revision.

```sh
p=examples/policies/fraud
data="$PWD/examples/test/fraud/transfer-verification"
codel compile -p "$p"
codel test -p "$p" -f "$data/request.json" --expected "$data/expected.json" \
  --fixture "$data/fixtures.json" --coverage
codel execute -p "$p" -f "$data/request.json" --fixture "$data/fixtures.json" \
  --fixture-case "manual review" --action-mode SIMULATE \
  --bindings examples/config/fraud/bindings.yaml
cargo test --locked -p codel --test scenarios
```

Pass the paths explicitly because the data lives outside the policy directory.
`test` checks the baseline and every named case. For `execute` and `explain`,
omit `--fixture-case` to run just the baseline.
The [SDK suite](../packages/codel-sdk-rust/tests/scenarios.rs) uses the
same offline provider and also replays each result. Synthetic replies
cannot contact a live service, persist State or dispatch Actions.

1. Read `request.json` and `expected.json` for the baseline.
2. Open `fixtures.json`. Its `responses` map supplies one synthetic reply
   per call key. Examples include `service.records.income`, `lookup.outstanding`,
   `feature.pending` and `commit`. A reply such as `{"error":"E_TIMEOUT"}`
   simulates a provider failure. A missing reply fails the run.
3. Each entry in `cases` starts from the baseline. Give it a unique `name`,
   the ordered `calls` and either `expected` or `error`. Use `facts` to replace
   top-level fields and `responses` to replace whole replies. A case-specific
   `as_of` takes precedence over `--as-of` and the suite's Unix timestamp.
4. Use `calls: []` for a path that skips every provider. Parallel calls
   appear in declaration order. Optional `check_args` checks selected fields
   or an exact scalar argument. The [budget fixtures](../examples/test/agent-governance/purchase-budget/fixtures.json)
   exercise a commit conflict and check `state_after` only for successful
   reservations. Each case starts with its own original State.

For example, in the [transfer cases](../examples/test/fraud/transfer-verification/fixtures.json)
change the model probability from `0.80` to `0.79`. Both can approve, but
only the first needs a verification request. A change in calls can matter
even when the final outcome stays the same.

## Risk management

How much financial exposure is acceptable?

| Entry point | What to compare |
|---|---|
| [Credit admission](../examples/policies/risk/pipelines/credit-admission.yaml) · [`loan.apply`](../examples/test/risk/credit-admission/request.json) | Debt service at 40% passes, above 40% requires review, and above 50% declines. An active default overrides the ratio. |
| [Credit scoring](../examples/policies/risk/pipelines/credit-scoring.yaml) · [`credit.score`](../examples/test/risk/credit-scoring/request.json) | Two late payments and 80% utilization give 80 risk points and decline. At 79.99% the same case scores 45 and goes to review. |
| [Credit limit](../examples/policies/risk/pipelines/credit-limit.yaml) · [`credit_limit_request`](../examples/test/risk/credit-limit/request.json) | With income of 600000 cents, scores of 600 and 700 qualify for limits of 500000 and 800000 cents. A lower qualifying income caps an offer at 300000. Overdue debt blocks offers. |
| [Risk pricing](../examples/policies/risk/pipelines/risk-pricing.yaml) · [`credit.rate`](../examples/test/risk/risk-pricing/request.json) | An unscored `ALL` Ruleset sets a base quote and applies one term premium. Grade B at 24 months returns 650 basis points in `results.set.rate_bps`. |
| [Exposure control](../examples/policies/risk/pipelines/exposure-control.yaml) · [`exposure.reserve`](../examples/test/risk/exposure-control/request.json) | Include pending reservations. Review starts at 90% utilization. Exceeding the limit declines. |
| [Overdue management](../examples/policies/risk/pipelines/overdue-management.yaml) · [`arrears.route`](../examples/test/risk/overdue-management/request.json) | At 30 days past due, open a servicing review. A disputed balance suspends automated outreach. |

The scoring example assigns more risk points for adverse indicators. The limit
example uses a separate credit score where a higher value qualifies for a higher
limit. Do not pass one score directly to the other policy.

## Fraud prevention

Can the identity, activity or transaction be trusted?

| Entry point | What to compare |
|---|---|
| [Account takeover](../examples/policies/fraud/pipelines/account-takeover.yaml) · [`login`](../examples/test/fraud/account-takeover/request.json) | A new device and five recent failures score 70 and trigger review. A blocked device declines before the history lookup. A new device alone puts the login on hold. |
| [Payment](../examples/policies/fraud/pipelines/payment.yaml) · [`payment.decide`](../examples/test/fraud/payment/request.json) | The [full walkthrough](guides/payment.md) combines online facts and an imported policy. The Ruleset scores 50 locally. The Pipeline returns `REVIEW` with `OPEN_REVIEW`. |
| [Transfer verification](../examples/policies/fraud/pipelines/transfer-verification.yaml) · [`transfer.submit`](../examples/test/fraud/transfer-verification/request.json) | At 0.80, call the identity Service. A pending check puts the transfer on hold. At 0.95, decline without calling the Service. |
| [Promotion abuse](../examples/policies/fraud/pipelines/promotion-abuse.yaml) · [`claim_coupon`](../examples/test/fraud/promotion-abuse/request.json) | Three accounts sharing a device trigger review. A repeat claim for the same campaign declines. |
| [Identity fraud](../examples/policies/fraud/pipelines/identity-fraud.yaml) · [`identity.verify`](../examples/test/fraud/identity-fraud/request.json) | Missing verification service results require review. A confirmed mismatch or revocation declines. |
| [Fraud ring](../examples/policies/fraud/pipelines/fraud-ring.yaml) · [`payout.screen`](../examples/test/fraud/fraud-ring/request.json) | If Graph coverage is incomplete, [verified links](../examples/policies/fraud/lists/verified-links.yaml) can still establish two confirmed neighbors. With a shared instrument that gives 90 points and declines. Otherwise incomplete coverage requires review. See the [cases](../examples/test/fraud/fraud-ring/fixtures.json). |

## Security

May this principal perform the requested operation on this resource?

| Entry point | What to compare |
|---|---|
| [Resource access](../examples/policies/security/pipelines/resource-access.yaml) · [`document.read`](../examples/test/security/resource-access/request.json) | A security administrator still needs the correct project and a document grant. |
| [Data export](../examples/policies/security/pipelines/data-export.yaml) · [`customer.export`](../examples/test/security/data-export/request.json) | Re-evaluate after each required approval. No approval overrides the hard record limit. |
| [Privileged operation](../examples/policies/security/pipelines/privileged-operation.yaml) · [`admin.role_change`](../examples/test/security/privileged-operation/request.json) | An independent approver and a current grant are mandatory. Authentication aged 300 seconds requires a fresh challenge. |
| [Data protection](../examples/policies/security/pipelines/data-protection.yaml) · [`support.respond`](../examples/test/security/data-protection/request.json) | Mask personal data and inspect the final response again. A secret or incomplete scan blocks delivery. |

## Agent governance

Does this exact action fit the delegated task, budget and data boundaries?

| Entry point | What to compare |
|---|---|
| [Tool call](../examples/policies/agent-governance/pipelines/tool-call.yaml) · [`tool.authorize`](../examples/test/agent-governance/tool-call/request.json) | A user confirmation cannot expand the delegated scope. |
| [Purchase budget](../examples/policies/agent-governance/pipelines/purchase-budget.yaml) · [`purchase.submit`](../examples/test/agent-governance/purchase-budget/request.json) | A purchase at the remaining limit can proceed after confirmation. One cent more is denied. |
| [Data transfer](../examples/policies/agent-governance/pipelines/data-transfer.yaml) · [`email.send_external`](../examples/test/agent-governance/data-transfer/request.json) | A clean scan of a summary cannot release a confidential source. |
| [Delegation](../examples/policies/agent-governance/pipelines/delegation.yaml) · [`agent.delegate`](../examples/test/agent-governance/delegation/request.json) | Check a nonempty permission `subset` against the parent grant. Reject a longer lifetime or a third delegation hop. |
| [Prompt injection](../examples/policies/agent-governance/pipelines/prompt-injection.yaml) · [`context.ingest`](../examples/test/agent-governance/prompt-injection/request.json) | Suspicious material is isolated for review. Even accepted text can only be used as untrusted data. |
| [Knowledge ingestion](../examples/policies/agent-governance/pipelines/ingest.yaml) · [`knowledge.ingest`](../examples/test/agent-governance/knowledge-ingestion/request.json) | Incomplete scan or Graph coverage requires review. The third flag since the last clean submission triggers a decline. A clean submission resets State. |
| [Task boundary](../examples/policies/agent-governance/pipelines/task-boundary.yaml) · [`task.step`](../examples/test/agent-governance/task-boundary/request.json) | Drafting a report is in scope. Emailing it is denied. An eligible step pauses when the task exhausts its budget. |

### Knowledge ingestion across requests

The [Pipeline](../examples/policies/agent-governance/pipelines/ingest.yaml)
calls the [inspection Service](../examples/policies/agent-governance/services/document.yaml)
and [Graph](../examples/policies/agent-governance/graphs/authors.yaml) coverage.
With complete coverage, the [Rule](../examples/policies/agent-governance/rules/flagged.yaml)
consults the [Model](../examples/policies/agent-governance/models/submission.yaml)
only after the detector misses and fewer than two blocked accounts are linked.
Use the [input schema](../examples/policies/agent-governance/input-schema.yaml)
and an initially absent [State](../examples/policies/agent-governance/states/strikes.yaml)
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

The [payment guide](guides/payment.md) walks through `payment.prepare`
and `payment.decide`. Both share the Fraud Registry and input contract.
Check each [source](../spec/0.1/schema/authoring.json) and its imports from
the domain root. Run both stages against the fixed test data.

```sh
p=examples/policies/fraud
data="$PWD/examples/test/fraud/payment"
codel test -p "$p" -f "$data/online/request.json" --expected "$data/online/expected.json" \
  --fixture "$data/online/fixtures.json"
codel test -p "$p" -f "$data/request.json" --expected "$data/expected.json"
```

- Compare the entry decision's `outcome`, ordered `reasons` (both `code` and
  `visibility`), ordered `actions` and the exact keys and values of `set`.
  For comparison, omitted lists count as empty and an omitted `set` as an
  empty map. Check reasons inside the trusted boundary before public filtering.
- If present, `state_after` maps State IDs to expected stored values at the
  request's resolved keys. Check the writes from a confirmed simulated commit.
  This assertion belongs only to the fixture. Keep it out of Pipeline results.

For knowledge ingestion start the sample request with two strikes,
complete coverage, no content hit, one linked account and a flagged
prediction. For request D above, [the fixture](../examples/test/agent-governance/knowledge-ingestion/expected.json)
expects a decline and three stored strikes for `author_42`. For payment use the
[fixed provider data](guides/payment.md#4-fixed-input-facts-and-host-mapping).

The host selects the appropriate policy and normalizes business units.
Use strings for identifiers, classifications and verification states, booleans for
verified claims, and nonnegative whole numbers for counts, credit scores and cents.
Use probabilities from 0 to 1 and 100 basis points per percentage point. The host must reject untrusted
claims and missing required facts. Represent a service outage explicitly where
the policy defines that outcome, as in the transfer timeout case.
A request that matches no Registry entry produces `E_NO_PIPELINE_MATCH`. The `tool.authorize` route handles valid authorization requests and explicitly declines unlisted tools. In these examples only a final
`APPROVE` permits the host to proceed within the original scope. On `REVIEW` or
`HOLD`, suspend the operation and re-evaluate with updated facts. On `DECLINE` or
any error, do not act. A local veto `PASS` never grants permission by itself.

## Revision History

| Date | Changes |
|---|---|
| 2026-12-17 | Show the Feature source and capability used by the Risk example. |
| 2026-12-17 | Move local Feature queries to SQLite and cover trusted customer lookups. |
| 2026-12-17 | Explain how to inspect an asset and its local bindings in Decision Studio. |
