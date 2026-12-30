# Typed Actions and reliable delivery

## Background

An [Action](../../../spec/0.1/action.md) is a named output of a completed
decision. A policy can request a case and a notification with different
arguments. One logical destination can have several subscribers.
The policy cannot observe their replies. The six [external resource
kinds](../../../spec/0.1/overall.md#external-capabilities) stay unchanged.

## Goals

- Evaluate arguments exactly once per evaluation, before committing State.
- Let applications use the standard Runtime for delivery. Keep destination
  addresses, credentials, authorization and recovery outside policy source.
- Recover a committed decision without repeating the policy. Retry individual
  deliveries with stable identities. Keep offline evaluation free of dispatch.

## Scope

The compiler resolves `import.actions` and checks arguments. The engine
computes intents. The Runtime uses trusted provider settings and a persistent
SQLite journal. The SDK and CLI opt into delivery explicitly. Human case
management, investigation and final approval remain application responsibilities.
A successful delivery acknowledges transport only. For example, publishing a
case request does not certify that an investigator approved it.

## Proposal

### Three modes

| Mode | Behavior |
|---|---|
| `RETURN_ONLY` | Default. Normal evaluation including State commits. Return the decision without invoking Action providers. |
| `SIMULATE` | Evaluate offline with supplied observations or no providers. Validate the provider references and show the intended destinations. No Action I/O or real State writes. |
| `DISPATCH` | Require a trusted resource configuration and a journal. Hosts may supply a stable request ID. Prepare the decision once, establish the State outcome, then attempt each destination. |

Keep transport responses separate from the engine replay record. Tests, replay,
diff and [offline backtesting](../backtesting/design.md) never dispatch. Compare
the ordered intents including typed parameters. Count occurrences by Action ID.

### Bind an Action to providers

The [transfer policy](../../../examples/policies/fraud/pipelines/transfer-verification.yaml)
selects a destination on each intent. The [resource file](../../../examples/config/fraud/resources.yaml)
defines the parameter contract once for all subscribers. For example, manual
review needs a queue and a separate audit record. Verification uses its own queue.
The following decision fragment assumes a successful prediction.

```yaml
actions:
  - action: OPEN_MANUAL_REVIEW
    to: open_manual_review
    params:
      transfer_id: "${facts.transfer_id}"
      operation: "${facts.operation}"
      probability: "${model.transfer_fraud_risk.probability}"
```

The output portion of `resources.yaml` is

```yaml
provider:
  - id: transfer_review_kafka
    type: mq
    driver: kafka
    brokers: ['${CODEL_TRANSFER_KAFKA}']
    topic: risk.manual_review

  - id: transfer_audit_http
    type: http
    url: '${CODEL_TRANSFER_AUDIT}'
    path: /review
    fields: [operation]

  - id: transfer_verification_kafka
    type: mq
    driver: kafka
    brokers: ['${CODEL_TRANSFER_KAFKA}']
    topic: risk.verify

destinations:
  open_manual_review:
    description: "Send a transfer to manual review"
    providers: [transfer_review_kafka, transfer_audit_http]
    params:
      transfer_id: {type: STRING, description: "Transfer ID"}
      operation: {type: STRING, description: "Operation name"}
      probability: {type: NUMBER, description: "Estimated fraud probability"}
  request_verification:
    description: "Request identity verification"
    providers: [transfer_verification_kafka]
    params:
      transfer_id: {type: STRING, description: "Transfer ID"}
      method: {type: STRING, description: "Verification method"}
```

The destination lists Kafka first and HTTP second. Reordering the connection
definitions has no effect on dispatch order. An empty parameter list requires
`params: {}` on the destination. For example, the
[identity probe](../../../examples/config/fraud/resources.yaml) checks the
service itself. Its Action and intent omit `params`. The receiver gets an
empty parameter object and no transfer or account details.

The [logical contract](../../runtime/resources.md#logical-contracts)
for `open_manual_review` requires the transfer ID, operation name and fraud
probability. The review queue uses the ID to find the transfer. The audit subscriber
receives only `operation`. Every destination needs a contract, including a destination with
`params: {}`. Every subscriber projection must use required
parameters. A catalog check catches a missing or mistyped argument before
simulation or dispatch.

Use a stable ID for each destination, including its parameter projection and
retry settings. Several Actions can share it if they expose every projected
key. Two topics on one Kafka cluster need distinct IDs. Reuse the environment
variable for the broker address. Evaluation and output providers share an ID
namespace. Use `type: mq` with `driver: kafka` or `driver: rabbitmq` for
message brokers. HTTP destinations use `type: http` without a driver.
A plain URL can be referenced by an Action. Adding `method`, `path`,
`fields`, `authorization`, `max_attempts` or an explicit allowlist of
`[action.deliver]` reserves it for delivery. The runtime never copies
Service credentials into an Action.

The host controls whether to dispatch. An Action without `to` always
stays in the decision and creates no delivery, even in `DISPATCH`. Before
evaluation, validate every Action referenced by a decision row, including
unselected rows. Reject missing resources, evaluation-only providers,
unauthorized pairs and unknown projected fields. One intent can produce
several deliveries, in the order specified by `providers`, without duplicating the intent.

### Authorize and limit delivery

A policy reference grants no authority. In `Runtime::from_repository` the
host first approves the exact provider settings, then supplies the permitted
provider IDs for each logical destination in `RuntimeContext.action_grants`. The
default empty map permits no outbound delivery. Never derive grants from the
policy. For example, permission to deliver `open_manual_review` to `transfer_audit_http`
applies to any Action selecting that destination. Validate which Actions
may select it before approving a policy. Standalone callers
using `Runtime::load` or the CLI must trust both the policy and the explicitly
supplied resource configuration. Use a host with grants for untrusted repositories.

Configure `fields` per provider to restrict the transmitted
parameter keys. Omitting it sends all declared arguments. An empty list sends
no arguments. Never forward facts, reasons, credentials, observations or
the whole decision implicitly. The receiver gets an envelope like

```json
{
  "execution_id": "ex_Nuf7B5_0TBe7qYcOpM",
  "delivery_id": "dl_jGMVZB_0TBakHBmja5",
  "action": "OPEN_MANUAL_REVIEW",
  "params": {"operation": "transfer.submit"}
}
```

| Provider type | Target and acknowledgment |
|---|---|
| `http` | Send JSON to the configured base URL with the optional path appended. Default `POST`, also `PUT` or `PATCH`. Include `Idempotency-Key`. A 2xx response acknowledges delivery. Redirects are disabled. |
| `mq` with `driver: kafka` | Supply bootstrap `brokers` and a `topic`. Send JSON to the selected partition (default 0) with the delivery ID as record key. Require one returned offset. This adapter uses plaintext Kafka on a trusted network. A key alone does not deduplicate records. |
| `mq` with `driver: rabbitmq` | Specify the full RabbitMQ management HTTP exchange publish URL. Set `routing_key` on the provider. Send a persistent JSON message with the delivery ID as `message_id`. Require 2xx and `routed: true`. This does not acknowledge consumer processing. |

HTTP and RabbitMQ accept an optional full Authorization header value
from a trusted environment variable. Use HTTPS for authenticated endpoints.
Do not let policy authors supply addresses, credentials or headers. Give each
deployment a separate journal and globally unique request IDs. Pin the
original provider configuration until all outstanding deliveries complete.

### Agent review delivery

Run the [Agent review example](../../examples.md#kafka-webhook-and-sms-delivery)
to follow two intents to three providers. The [policy](../../../examples/policies/agent-governance/pipelines/agent.yaml)
evaluates the disclosure model once. At a score of 0.91 the selected row
requests a review and a notification. The [resource file](../../../examples/config/agent-governance/resources.yaml)
uses separate field lists so no destination receives the original text.
Each envelope has the same `execution_id` and its own stable `delivery_id`.
The host in this example also supplies a `request_id`.

1. The Kafka consumer reads a review event from partition 0 of
   `agent.disclosure.review`. The record key is the delivery ID. The consumer
   can store that ID with the processed event to suppress duplicates.
2. The review Webhook accepts a POST to `/webhooks/review`. It can use the
   request ID to correlate the case with the Kafka event and the
   `Idempotency-Key` header to avoid opening the same case twice.
3. The SMS gateway uses HTTP. The gateway receives this
   JSON envelope at `/v1/sms` with the delivery ID as its `Idempotency-Key`.

```json
{
  "request_id": "agent-review-17",
  "execution_id": "ex_Nuf7B5_0TBe7qYcOpM",
  "delivery_id": "dl_jGMVZB_0TBakHBmja6",
  "action": "NOTIFY_REVIEWER",
  "params": {
    "recipient_group": "disclosure_on_call",
    "template_id": "outbound_review_pending"
  }
}
```

The gateway resolves the on-call group to phone numbers, renders the approved
template and translates the request to its SMS vendor's API. A 2xx response
acknowledges gateway acceptance. Handset delivery requires a separate vendor
receipt. Keep phone numbers and vendor credentials at the gateway.

The [local exercise](../../../tests/runtime/agent_actions.py) supplies temporary
loopback addresses through environment variables. It invokes Codel directly
with the original resource configuration. The gateway records the first
request and returns HTTP 504 to model an acknowledgment lost at a proxy.
The first dispatch reports `SUCCEEDED`, `SUCCEEDED`, `UNKNOWN`. Running
`recover-actions` with the same journal and request ID retries only the
SMS delivery. The gateway recognizes the original key and acknowledges the
duplicate. The final attempt counts are 1, 1 and 2. The in-memory receiver
lasts one run. A deployed gateway must persist the key atomically with the
queued notification.

### CLI and SDK

Try the offline plan from the repository root. `SIMULATE` reads the resource
contracts and delivery routes from the same file. It cannot send even if
the routes point to a live broker.

```sh
p=examples/policies/fraud
data="$PWD/examples/test/fraud/transfer-verification"
codel execute --policy "$p" -f "$data/request.json" --fixture "$data/fixtures.json" --fixture-case "manual review" \
  --offline --action-mode SIMULATE --resources "examples/config/fraud/resources.yaml"
```

The example supplies a model probability of 0.82 and an unavailable identity
check. Inspect both destinations and confirm that the audit provider omits the
probability. For a recorded observation array, pass `--fixture` and the
recorded `--as-of` without a case name. The
simulation path opens no evaluation connectors. It returns the decision
and a `dispatch_plan` with Action IDs, provider IDs and projected parameters.

Codel validates provider settings and literal destinations when reading the
resource configuration. `RETURN_ONLY` and `SIMULATE` leave outbound endpoint variables
unresolved. The first live dispatch or recovery that needs destinations
resolves and validates them, then pins them for that Runtime. A new dispatch
checks all referenced actions before evaluation and State writes. Credentials
are checked separately. An embedding host can reject a declaration before
Codel resolves its address. Naming a provider never enables delivery by itself.

For the shared Fraud configuration, set `CORINT_SCENARIO_CHECKS` to the
test endpoint serving verification and model requests. Use the database
settings from the [local runner](../../../examples/test/run.py) for the
other routes. For delivery, set `CODEL_TRANSFER_KAFKA` to the broker address and `CODEL_TRANSFER_AUDIT`
to the audit Webhook base URL. Provision the `risk.manual_review` and
`risk.verify` topics and a private journal directory. The commands below
contact live providers. See also the [Agent example](../../examples.md#dispatch-directly-with-codel)
for a standalone CLI deployment with an SMS gateway.

```sh
resources="examples/config/fraud/resources.yaml"
db="${CODEL_JOURNAL:?set a journal path}"
codel execute --policy "$p" --facts "$data/request.json" --as-of 1767225600 --action-mode DISPATCH --resources "$resources" --journal "$db" --request-id transfer-17
codel action-status --journal "$db"
codel action-status --journal "$db" --request-id transfer-17
codel recover-actions --resources "$resources" --journal "$db" --request-id transfer-17
```

### Request identity

Standalone Codel and Playground send `execution_id` and `delivery_id`.
They omit `request_id`. A standalone `execute --action-mode DISPATCH` starts
a new execution on each invocation. Use `action-status --journal FILE` to
find pending keys and `recover-actions --execution-id ID --journal FILE
--resources FILE` to retry an existing execution without evaluating it again.
Keep the same identity and journal when resending a committed record.
Outstanding entries from older journals retain the original message format
on retry, including any previously supplied request ID.

A host can assign a case-sensitive `request_id` once per logical request.
Pass it as `--request-id` for CLI dispatch. Use a nonblank string of at most
256 UTF-8 bytes with no control characters. Keep it unique across deployments
that share a receiver. Reuse it for every attempt, status lookup and recovery.
The report, journal and outgoing messages carry the same value. The policy
does not generate or read it.

Codel assigns an `execution_id` (for example `ex_Nuf7B5_0TBe7qYcOpM`)
before evaluating a new journaled request. Dispatch, status and recovery
reports share this ID. Older journal entries without it replay unchanged.
Each provider delivery has a separate [delivery ID](#delivery-and-recovery).

For an HTTP host such as Corint Decision, persist the first execution's
`request_id` with the caller's `Idempotency-Key` before releasing a result.
A retry can have its own trace header. Use the saved response body's
`request_id` for correlation and delivery, never a retry's new header.
A transport request alone cannot deduplicate a second submission. Decision
returns intents by default. Its isolated test delivery includes both the
original request ID and execution ID.

Repeating dispatch checks
the policy revision, original facts, evaluation time and State namespace.
Pin `--as-of` for repeat calls. Use `recover-actions` when only the ID is
available. Recovery requires neither policy files nor the original facts.
A successful command may return `complete: false`. Monitor that flag and
the per-target receipts. A committed decision with no writes reports
`state_committed: false`.

The Rust SDK with the `runtime` feature exposes `Policy::dispatch(facts,
as_of, runtime, request_id, journal)`, `Runtime::recover_actions(journal,
key)`, `Runtime::action_status(journal, optional_key)` and
`Policy::simulate_actions(resources, decision)`. The latter plans deliveries
for an already evaluated offline result. Keep the original decision and
the delivery report separate. Pass `None` as the Rust request ID for standalone
execution. The lookup key is the execution ID in standalone mode and the
request ID when supplied by a host. The managed bindings expose these operations.

| SDK | Dispatch | Resume | Inspect |
|---|---|---|---|
| Python | `dispatch(facts, as_of, request_id, journal)` | `recover_actions(request_id, journal)` | `action_status(journal, request_id)` |
| TypeScript and Java | `dispatch(facts, asOf, requestId, journal)` | `recoverActions(requestId, journal)` | `actionStatus(journal, requestId)` |
| Go | `Dispatch(facts, asOf, requestID, journal)` | `RecoverActions(requestID, journal)` | `ActionStatus(journal, requestID)` |

After reconciling an interrupted evaluation, call `Runtime::abandon_action(journal, key)`
in Rust, `abandon_action(journal, key)` in Python, `abandonAction(journal, key)`
in TypeScript or Java, or `AbandonAction(journal, key)` in Go.

For standalone Python dispatch, use `dispatch(facts, as_of, journal=path)`.
Pass `journal=path, execution_id=report["execution_id"]` to `action_status`
or `recover_actions` for that execution.

### Commit protocol

The crash window in a naive post-return Outbox starts when State commits
and ends when the host first persists the intent. Close it by writing the
**prepared** decision, immutable commit batch and delivery plan *before*
issuing the commit. The journal coordinates two durable systems. It requires
a State backend with durable transaction receipts and idempotent submission
of the same batch under the same transaction ID.

| Durable state | Work permitted on recovery |
|---|---|
| Evaluating | No State commit or dispatch has begun. An interrupted evaluation may have invoked a Service. Reconcile externally before starting another evaluation. |
| Prepared | No delivery. Resolve the exact transaction using its receipt. If missing, resubmit only the same batch with the same ID to an idempotent backend. |
| Rejected | No delivery. A confirmed conflict requires a new evaluation with a new request ID. |
| Committed | Return the saved decision. Resume outstanding deliveries only. A decision without writes can go directly here. |

An unknown commit outcome leaves the record prepared. Never substitute a new
transaction, assume failure, release a decision or perform a compensating State
write. Keep State receipts until the journal can prove finality. If the commit
succeeded and the process died before the journal advanced, the stored receipt
allows recovery without applying the increment twice. Keep the journal and
State store together in backup and recovery plans. Losing either side of this
protocol breaks its guarantees.

### Delivery and recovery

Each receipt names its `action`, logical destination `to` and `provider`.
Codel allocates one case-sensitive `delivery_id` per provider when it prepares
the plan. A new ID has 21 characters, for example `dl_jGMVZB_0TBakHBmja5`.
The six-character Base62 segment identifies the generating process. The last
11 Base62 characters encode 41 bits of wall-clock milliseconds since
2024-01-01 UTC, 10 random node bits and 12 sequence bits. The policy's
`as_of` has no effect on this clock. Cross-process uniqueness is probabilistic.

Read the ID from the receipt or message. Keep the exact value, including
case, as the HTTP idempotency key, Kafka record key or RabbitMQ message ID.
Recovery reuses the saved key, including the original SHA-256 key in older
journals. Receivers must accept both formats while old receipts remain.

Rust hosts sending an already committed decision can call
`Policy::plan_committed_actions(runtime, decision, execution_id, request_id)`
with the original execution ID and an optional host request ID once and retry `send()` on the same plan.
It skips acknowledged providers. Each call to the one-shot
`deliver_committed_actions` creates a fresh plan with fresh IDs.
Use journaled dispatch for recovery across restarts.

Preserve the original request
identity and destination identity across retries. Reject reuse for a different
request, revision or destination. Persist individual success immediately.
If Kafka accepts a case and the audit webhook fails, retry only the webhook.
An acknowledgment can be lost after the receiver acted. Consumers must
deduplicate by delivery key, including across timeouts and process restarts.
This provides at-least-once attempts with recovery, without promising
exactly-once effects at an arbitrary receiver.

Report committed decisions separately from delivery receipts. Treat partial
failure as outstanding work. Operators must monitor unresolved journal entries
and schedule recovery. A retry never re-runs the policy. The order of the
intent array does not guarantee downstream completion order.

### Operating the journal

SQLite uses full synchronous commits and one exclusive dispatcher lock per
journal. Store it on a local persistent filesystem. Never delete the lock
file or use aliases, network mounts or independent copies of a live journal.
A competing writer gets `E_ACTION_BUSY` and can back off. Run a single
dispatcher per journal or partition by stable request ID. Keep the
directory private. Prepared entries include evaluated parameters and State
values. Restrict filesystem permissions and encrypt storage as appropriate.
The journal keeps terminal rows to suppress duplicates. Size retention to
cover the full retry and audit horizon. There is no automatic purge.

1. Poll `action-status` without an ID for outstanding work. Inspect each
   ID separately. `EVALUATING` means no State commit has been submitted.
   If the original process is gone, reconcile earlier Service calls.
   Recovery refuses to repeat them with `E_ACTION_INTERRUPTED`. After
   reconciliation, use `codel abandon-action --journal FILE --execution-id ID`
   (or `--request-id ID` for a host request) to mark the entry `REJECTED`.
   Only interrupted `EVALUATING` entries can be abandoned. The key remains
   reserved. Use a fresh ID for any subsequent evaluation.
2. For `PREPARED`, restore the original State binding and retry recovery.
   Before checking or submitting a State commit, recovery validates each
   unfinished Action against the current destination parameter signature.
   If the signature rejects the frozen intent, restore a compatible binding
   and retry with the same request ID. Completed receipts stay complete.
   Dispatch with State writes supports SQLite, PostgreSQL and Redis stores
   with durable receipts. Use persistent storage and retain the receipts.
   Keep the original namespace and State destination. SQLite uses the
   canonical database path and a persisted database instance ID. Older entries
   that recorded only the path still require the original database at that path.
   Remote State checks the resolved connection URL
   and store namespace, so a credential change in that URL also affects
   recovery of prepared transactions.
   A custom commit callback or ordinary remote HTTP endpoint cannot
   supply this guarantee. The built-in receipt is keyed by the transaction
   ID and checked against a digest of the exact batch. A confirmed conflict
   ends in `REJECTED`. A timeout leaves `PREPARED` with `E_STATE_COMMIT`.
   Do not dispatch from a tentative response.
3. For `COMMITTED`, inspect `dispatch_receipts`. Each delivery moves from
   `PENDING` to a durably recorded `IN_FLIGHT` before sending. An HTTP
   rejection is `FAILED`. A lost or ambiguous acknowledgment is `UNKNOWN`.
   A crash with `IN_FLIGHT` is also ambiguous. Persist `SUCCEEDED` before
   proceeding. Recovery skips confirmed deliveries, even after provider reordering.
   Recheck grants for unfinished pairs only. The saved digest covers the
   resolved destination, projection, timeout and attempt limit. Authorization
   headers can rotate. Restore changed destinations before retrying. Newly
   added providers do not receive historical messages.
4. Each request or recovery call makes up to `max_attempts` (1–5, default 1)
   per unfinished target. Automatic retries apply only to `UNKNOWN`, with
   backoff of 100, 200, 400 and 800 ms. `timeout_ms` bounds each delivery
   attempt (1–120000, default 10000). A timeout does not prove cancellation.
   Maintain an external recovery schedule for outstanding IDs, alert after
   repeated failures and correct rejected requests before resubmission.
   Reuse the same key across retries. A consumer should atomically store
   that key together with its business effect.
5. For `E_ACTION_JOURNAL`, restore storage and inspect the original ID
   before taking any other action. The last durable phase is authoritative.
   An ID reused for different input returns `E_REQUEST_ID`. Never reset
   the journal to bypass a collision.

The dispatcher is synchronous and runs outside the evaluation budget.
Account for all delivery attempts in caller deadlines. If a business operation
requires proof of execution, keep that operation pending until its own
acknowledgment arrives. An approved policy alone cannot prove an account
was frozen or a transfer was released.

## Impact

This change replaces string actions across policies, SDK results, examples,
recordings and comparison tools. Declare former names once, reference them
with `{action: ID}` and put per-action fields under `params`. Keep `set` for
response fields. Move actions out of child Pipelines and into the appropriate
entry decision. Recompile and regenerate expectations and evidence.

For an existing provider-based journal, stop all writers and back up the
database. Keep the exact ID originally supplied for each stored request.
The first writable open (`recover-actions` or `DISPATCH`) upgrades the key
column and JSON field together. Read-only status queries need the upgraded
journal. A recorded State transaction and its delivery IDs keep their original
values. Coordinate the envelope change with receivers before resuming. A
receiver must still deduplicate an earlier attempt by `delivery_id`.

For deployments upgrading from separate routing tables, stop new submissions
and finish outstanding work with the original binary, journal and resource configuration.
Archive the journal for status checks with that binary. Use a fresh journal
and fresh request IDs after cutover. Reusing past IDs in a new journal can
duplicate effects. Set `to` on each delivery intent and declare that logical name under
the top-level `destinations` map with an explicit `providers` list. Remove the old routing tables. The new receipt format and
delivery keys are incompatible with the old ones.

## Verification

Exercise invalid types, missing imports, failed expressions, lost commit
acknowledgments, interruptions before and after delivery, changed resource configuration,
duplicate request IDs, partial fan-out and offline isolation. Inspect the
stored counter and the receiver's deduplicated effects as well as receipts.

Run `cargo test --workspace --locked --all-features` and
`bash tests/bindings/run.sh` from the repository root. The latter includes
a [process interruption test](../../../tests/runtime/actions.py) with a local
HTTP receiver. For an additional [broker integration test](../../../tests/runtime/action_brokers.py),
run `cargo build --locked -p codel-cli --features kafka,rabbitmq` and `python3 tests/runtime/action_brokers.py`
with Docker available. It starts disposable Kafka and RabbitMQ instances,
dispatches one decision twice, runs recovery and checks the key and payload
of each delivered message.

## Revision History

| Date | Changes |
|---|---|
| 2026-12-26 | Allocate Base62 delivery IDs once per provider and retain existing keys on recovery. |
| 2026-12-22 | Explain pending Action validation during recovery. |
| 2026-12-18 | Move destination selection to each intent and use the Catalog parameter signature. |
| 2026-12-18 | Distinguish transfer IDs from operation names and document fixed signals. |
| 2026-12-18 | Share one inline destination signature across subscribers. |
| 2026-12-18 | Name the example delivery providers by transport. |
| 2026-12-18 | Show one logical parameter contract for multiple subscribers. |
| 2026-12-17 | Select broker drivers under MQ and HTTP destinations through Action references. |
| 2026-12-17 | Use the original request ID throughout dispatch, recovery and delivery. |
| 2026-12-17 | Select a logical destination with `to` and authorize its subscribers during dispatch and recovery. |
| 2026-12-17 | Use one resource configuration for evaluation and delivery. Resolve output addresses only for live dispatch and recovery. |
| 2026-12-17 | Add an Agent review example with Kafka, Webhook and SMS recovery. |
| 2026-12-17 | Align the examples with shared offline provider fixtures. |
| 2026-12-17 | Define typed intents, receipt-based State recovery and per-destination dispatch. |
