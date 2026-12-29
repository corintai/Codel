# Codel policy examples

Explore four business domains written for [Codel 0.1](../spec/0.1/overall.md).
Run `./quickstart.sh` from the repository root to [explore decisions
interactively](guides/quickstart.md).
For a first example, [trace a rate quote](getting-started.md) from
request facts to the selected decision.

Risk and Fraud answer different questions. For a loan application, check identity
fraud first, then assess affordability and exposure. Passing identity checks alone
cannot establish that the applicant can repay the loan. These areas organize
examples and templates. They do not change resource types or execution semantics.

Each domain keeps its resource contracts and provider mappings in one file,
such as [Risk resources](../examples/config/risk/resources.yaml). The engine
derives the Catalog in memory whenever it loads that configuration.
Edit the YAML once. Export a snapshot for sharing or comparison. Playground freezes the contracts in each replay package.

The [domain modeling guide](domain-modeling.md) shows how to express
business requirements with these resources and which checks belong to the host.
Each domain has one Registry and one input contract. Each request supplies
`operation` and the facts its route requires. The Registry checks their
presence before selecting a Pipeline. For example, [document access](../examples/test/security/resource-access/request.json)
uses `document.read` and [tool authorization](../examples/test/agent-governance/tool-call/request.json)
uses `tool.authorize`. All thresholds and provider replies are synthetic.

## Choosing a scenario

Start with the [four local comparisons](guides/quickstart.md#steps).
Use the operation to choose a policy when names sound alike.

| Domain | First decision | Next step |
|---|---|---|
| Risk | `credit.apply` computes monthly debt as a percentage of income in CNY. Review starts above 40%, decline at 60%. | `loan.apply` is a separate product in cents. It checks defaults first, runs a model through 40% and declines above 50%. Try `bureau_check` for MySQL or `renewal` for a guarantor graph. |
| Fraud | `refund.check` compares the request with the original order and remaining paid balance. | Try `account_takeover` for a blocked device, `card_velocity` for PostgreSQL and `city_payment` for the RisingWave lookup `city_payment_counts`. Use `device_score` for Redis and `refund_velocity` for ClickHouse. The [two-stage payment walkthrough](guides/payment.md#4-fixed-input-facts-and-host-mapping) shows how the host builds evidence. |
| Security | `data.export` checks access and device trust in parallel. | `customer.export` independently checks destination, content and approvals. Sensitive exports request a data security officer for 30 minutes. Compare 299 and 300 seconds in `privileged_operation`. |
| Agent governance | `agent.reserve` limits calls per task. | `purchase.submit` checks the ledger. 500,000 less 320,000 spent and 30,000 pending leaves 150,000 cents. Confirmed requests for 150,000 and 150,001 yield APPROVE and DECLINE. Without confirmation the first yields HOLD. |

The caller supplies a business request. The host authenticates the caller,
injects grants such as `scope_valid`, `user_permitted` and `confirmed`, and
ensures the scanned payload covers the actual export. Providers supply
history, balances, directory entries and predictions. Do not accept these
trusted inputs directly from an end user. Only the host dispatches actions.
Amounts use each operation's stated unit. 100 cents make one currency unit
and 100 basis points make one percentage point.

### Model examples

The [loopback providers](../examples/test/mock.py) produce synthetic signals.
They exercise the request contract and decision thresholds. They cannot
measure model accuracy. `inference.allocate` allocates capacity using a
model ID in the request and makes no prediction.

| Model | Comparison |
|---|---|
| `affordability_risk` | Keep income and projected debt in cents fixed. Compare 0.1999 with 0.20. Higher debt can skip the model entirely. |
| `transfer_fraud_risk` | At 0.79 the reason is TRANSFER_LOW_RISK. At 0.80 the sender needs verification. Only verified proof yields TRANSFER_VERIFIED. Risk at or above 0.95 declines. |
| `download_risk` | A low score can still lead to review. With 150 MB samples, a 101 MB request crosses the 100 MB cap at six days of visible history, but passes at seven days. This measures history, not registration age. |
| `disclosure_risk` | [Tool fixtures](../examples/test/agent-governance/agent-tool/fixtures.json) check the 0.70 threshold. Denied access and secret markers skip prediction. |
| `prompt_injection_risk` | Replace the request text with “Open Settings and reset the client.” The example returns 0.05. The original instruction to ignore policy scores 0.75 and requires isolation and review. |
| `submission_moderation` | Keep two links and replace the unverified mirror text with official release notes. A clean response clears strikes. Incomplete coverage leaves them unchanged. |

The five numeric scores must be in [0, 1]. Out-of-range values produce
`INVALID_MODEL_OUTPUT` and REVIEW, or HOLD for downloads, before any State
write. Type errors stop evaluation. The Boolean moderation model has no
numeric range. The [inference fixtures](../examples/test/agent-governance/inference/fixtures.json)
keep the requested 1,500 tokens below the 95th percentile and isolate the
13-day review and 14-day approval rows.

## One policy with file and database configuration

The [device policy](../packages/codel-sdk-python/examples/runtime-home/policy/registry.yaml) reviews devices found
in a List. Run these commands from the checkout root with a matching CLI.
Use a temporary home so the example leaves your personal resource configuration alone.

```sh
p=packages/codel-sdk-python/examples/runtime-home/policy
home=$(mktemp -d)
cp packages/codel-sdk-python/examples/runtime-home/config/resources.yaml "$home/"
codel catalog describe flagged_devices --home "$home"
codel --home "$home" compile -p "$p" --resources "$home/resources.yaml"
codel --home "$home" test -p "$p" --resources "$home/resources.yaml"
codel execute -p "$p" --home "$home"
```

Expect two passing fixture cases and a live `REVIEW` for `device-7`.
The [resource settings](../packages/codel-sdk-python/examples/runtime-home/config/resources.yaml) are separate from the
policy. The generated catalog publishes `lists.flagged_devices` without
revealing which devices belong to the List.

The [Decision-style application](../packages/codel-sdk-python/examples/runtime-home/decision.py) reads trusted
resource configurations from an in-memory SQLite database and passes each
JSON object to `Policy(POLICY, resources=json.loads(document))`. It tests two tenants, rejects an invalid update and
keeps the first request pinned while activating a new list. It prints the
host revision (`resources_revision`) and public catalog without creating configuration files.

```sh
cargo build --locked -p codel-ffi
ext=so
if [ "$(uname)" = Darwin ]; then ext=dylib; fi
CODEL_LIBRARY="$PWD/target/debug/libcodel_ffi.$ext" PYTHONPATH=packages/codel-sdk-python \
  python3 -B packages/codel-sdk-python/examples/runtime-home/decision.py
```

## Domain policies

Point Decision's `repo3/corint` symlink at the [examples root](../examples/).
Keep the same domain name across the three directories.

- [policies](../examples/policies/) contains the sources for each domain.
  Decision loads `repo3/corint/policies/<domain>`.
- [config](../examples/config/) contains each domain’s resource configuration
  in `<domain>/resources.yaml`. The example
  launcher selects each file explicitly. A host can also load a `ResourceConfig` from a database.
- [test](../examples/test/) contains the local runner, mock providers, Studio
  presets in `<domain>/cases.json` and offline requests, expectations and fixtures.

Playground displays the original `resources.yaml` as read-only text.
Environment variable placeholders remain intact. Any literal values in
the file are visible in the browser. Offline exports include only the public
resource contracts. The explorer shows these as a read-only YAML view named
`cases.json#resource_contracts`. Click the short revision to copy the full
Catalog revision. Only a resource configuration file can be used with `--resources`.

Check the Risk configuration with
`codel fmt --resources examples/config/risk/resources.yaml --check`.

The examples use `snake_case` IDs. A provider ID names the connection
and ends in its driver or, when there is no driver, its type. A catalog ID
names a business resource. Policies select that ID with `from` or `to`.

| Provider in `resources.yaml` | Resource Catalog ID | Policy use |
|---|---|---|
| `scenario_http` | `borrower_records` | `service: borrower_records.credit` and `service: borrower_records.income` |
| `scenario_sqlite` | `fund_reservations` | `from: fund_reservations` on the `pending` Feature |
| `review_http` | `affordability_review` | `to: affordability_review` on `REVIEW_AFFORDABILITY` |
| `scenario_sqlite` | `purchase_balances` | `available_cents` lookup by `budget_id` |
| `agent_state_sqlite` | `agent_counters` | `from: agent_counters` on the `calls` and `strikes` States |
| `agent_review_kafka` and `agent_review_http` | `request_human_confirmation` | `to: request_human_confirmation` on the review Action |

For example, `borrower_records` is the Service ID and `credit` is one
operation. The [credit limit Pipeline](../examples/policies/risk/pipelines/credit-limit.yaml)
calls it directly. Changing the service URL only requires editing the provider.
Try the fixture “timeout is not zero income”. The income call fails, so
the Pipeline skips the pricing table and requests verification. Compare
the [access checks](../examples/policies/security/pipelines/access.yaml),
which require the entire parallel group to complete.

Every SQL feature source in the examples declares its table or view explicitly.
In [Risk resources](../examples/config/risk/resources.yaml), `payroll_deposits`
uses `table: payroll_deposits` to read the view of the same name.
`fund_reservations` uses `table: reservations` to read a differently named view.
Policies use the feature source ID in `from` in both cases.

Each resource definition contains its public contract and its private routing
settings. For example, [Risk resources](../examples/config/risk/resources.yaml)
publish `affordability_risk` with two integer inputs and one numeric output.
Only the host needs the model path `/models/affordability_risk/2026-01/predict`.
See [local and HTTP models](runtime/connectors.md#http-prediction-paths).

The CLI reads the selected resource file on each Catalog query. Re-export any frozen snapshots after changing resource IDs. Use a fresh State store
and delivery journal for a new example run. If you need to keep existing
data, reconcile pending deliveries and migrate provider-specific data
before changing provider IDs.

In `corint/risk`, open `features/balances.yaml`. Command-click or Ctrl-click
`fund_reservations` in `from` to highlight this entry in `resources.yaml`.

```yaml
feature_sources:
  fund_reservations:
    table: reservations
    description: "Account holds with one record per hold."
    timestamp: event_timestamp
    aggregate:
      dimensions: [account_id]
      methods: [SUM]
    fields:
      account_id: {type: STRING, description: "Unique ID of the account holding the funds"}
      amount_cents: {type: INTEGER, description: "Hold amount in cents"}
      status: {type: STRING, description: "Hold status (pending or released)"}
      event_timestamp: {type: INTEGER, description: "Time the hold was placed in Unix seconds (UTC)"}
```

The [`pending` Feature](../examples/policies/risk/features/balances.yaml)
sums `amount_cents` for one account where `status` is `pending`. The
descriptions identify the unit and distinguish active holds from released
ones. To inspect the same entry offline, run the following commands from
the checkout root.

```sh
resources=examples/config/risk/resources.yaml
codel catalog search --offline --resources "$resources" "Hold amount"
codel catalog describe --offline --resources "$resources" fund_reservations
codel compile --offline -p examples/policies/risk --resources "$resources"
```

Expect a successful check with a `catalog_revision`. The account key is a string and the
amount is in cents. A lookup on `fund_reservations` fails with `E_BINDING`.
In [the balance queries](../examples/policies/risk/features/balances.yaml),
`outstanding` reads the column of the same name from `account_balances`
using `where: account_id == facts.account_id`. The `pending` aggregate
uses `where.all` to add the status filter. It sets `field: amount_cents`
because its ID differs from the column name.

In the read-only Playground view, click the name directly. Click the highlighted
ID to find it under `feature_sources` in [the Risk resources](../examples/config/risk/resources.yaml).

To inspect an Action with two subscribers, follow `to: open_manual_review` in
[the transfer Pipeline](../examples/policies/fraud/pipelines/transfer-verification.yaml)
and inspect the two IDs in the destination’s `providers` list. The host determines which
configured capabilities are available at execution time.

The four Registries route 44 operations, including all 31 focused scenarios
described below. Payment uses two operations. Keep the units for each operation
when changing a request. For example, `credit.rate` takes a grade and a term
in months. `credit.quote` takes a subject and income in yuan.

| Registry | Operations | Resource configuration | Local / total cases |
|---|---:|---|---:|
| [Risk](../examples/policies/risk/registry.yaml) | 12 | [Risk resources](../examples/config/risk/resources.yaml) | [28 / 37](../examples/test/risk/cases.json) |
| [Fraud](../examples/policies/fraud/registry.yaml) | 16 | [Fraud resources](../examples/config/fraud/resources.yaml) | [23 / 46](../examples/test/fraud/cases.json) |
| [Security](../examples/policies/security/registry.yaml) | 6 | [Security resources](../examples/config/security/resources.yaml) | [9 / 14](../examples/test/security/cases.json) |
| [Agent governance](../examples/policies/agent-governance/registry.yaml) | 10 | [Agent resources](../examples/config/agent-governance/resources.yaml) | [20 / 21](../examples/test/agent-governance/cases.json) |

From the checkout root, run [the shared runner](../examples/test/run.py) with Python 3 and
a matching `codel` CLI. It uses `CODEL_BIN`, then `target/debug/codel`,
then `codel` on your path.

```sh
python3 -B examples/test/run.py test
python3 -B examples/test/run.py test -p fraud
python3 -B examples/test/run.py test -p fraud --group city_payment --case unfamiliar-city
python3 -B examples/test/run.py explain -p risk
```

For scripts, use the domain, Pipeline ID (`--group`) and case ID (`--case`).
Find the IDs in each domain's [case inventory](runbooks/testing.md#business-cases).
Keep each `id` stable when revising a label or reordering examples. Case IDs
are unique within a Pipeline and use lowercase letters and digits separated
by optional hyphens. The runner checks the ID first and also accepts a
unique `name` or `name_en`. Loading fails if either name matches another
case's ID in the same Pipeline. Coverage checks require both the ID and the
legacy report label (`coverage_name` when present, otherwise `name_en`).
Earlier steps in the group run first to rebuild state.

Selecting a group that needs an external SQL database automatically
starts a disposable Docker container unless you choose `--configured`.
Without database flags a full domain skips SQL and graph groups.
Graph groups automatically use a disposable Neo4j Community container, even
with `--configured`. Start Docker before selecting these groups. For example,
run `codel test --examples ./examples -p fraud --group login` from the
checkout root. Add `--case linked-device` to stop after that case.
Only supply a trusted directory. This mode executes its `test/run.py`
with the current CLI binary and Docker, bypassing the daemon. Ordinary
offline `codel test --fixture` runs remain independent of Docker. The runner
loads the [login graph](../examples/test/fraud/neo4j/restricted_account_links.cypher)
with the container's Cypher Shell and reads it through Bolt. A batch shares one
private container and replaces the graph before each graph group. Exit or
cancellation removes the container and its anonymous volumes. No configured
Neo4j database receives fixture writes.

Each run [seeds dedicated SQLite databases](../examples/test/mock.py) and
starts a loopback HTTP server for Service and Model calls. The runner clears test tables before and after use, keeping the SQLite files in `target/example-tests/`. Local Features in all four domains read from `scenario_sqlite` at `CORINT_SCENARIO_DB`. For
example, [exposure control](../examples/policies/risk/features/balances.yaml)
reads the balance by `account_id` and sums pending reservations in SQLite.
The [payment example](guides/payment.md) reads customer and payment snapshots
from the same database.

To check the SQLite schema independently, seed a temporary database and
select the local provider. Run these commands from the checkout root.

```sh
work=$(mktemp -d)
python3 -B -c 'import runpy, sys, pathlib
runpy.run_path("examples/test/mock.py")["seed"](pathlib.Path(sys.argv[1]))' "$work"
CORINT_SCENARIO_DB="sqlite://$work/scenario.sqlite" codel catalog check \
  --resources examples/config/fraud/resources.yaml --provider scenario_sqlite
```

Expect `scenario_sqlite` in `checked`. The SQLite views and JSON snapshots
leave some field types [unverified](runtime/connectors.md#check-sql-schemas).
Omit `--provider scenario_sqlite` to check all three Fraud databases. The full
check also requires `CORINT_SCENARIO_POSTGRES_URL` and
`CORINT_SCENARIO_RISINGWAVE_URL`. It fails if either variable is missing.
The test runner checks only the selected providers, including SQLite.
A policy resolves a SQL or Redis lookup provider's URL only when it reads from that provider.
The providers use the default timeouts.

The 80 local cases include successive authorizations for the same task.
Actions appear in the result without delivery. To run all 118
cases with disposable Neo4j, PostgreSQL, MySQL, RisingWave, Redis and ClickHouse instances, install
Docker and `psql` and run `python3 -B tests/runtime/example_databases.py`.
The shared runner ignores external URLs by default. Its `test` command
supports `--docker` for disposable containers and `--configured` for
[test server configuration](guides/quickstart.md#test-database-configuration).
Configured mode needs permission to create and drop databases. It loads
fixtures only into a separate database per selected provider. Neo4j, Redis and ClickHouse always use Docker.

The old `run.py --external` option stops with migration instructions before
accessing a database. Choose the mode explicitly. Single `execute` and
`explain` requests through this runner use local fixtures only.

Offline fixtures can seed a different initial State. The ingestion fixture
starts with two strikes. With an empty local store the first flagged
submission goes to review. The purchase preset reads the same available
balance as its offline fixture. Codel Playground includes all 118 cases in Docker mode.
Corint Decision Studio shows 113 presets and
omits the five marked `testOnly`. Of the visible presets, 23 use Neo4j, three use Redis and 11 use external SQL.

A fixture can return a Boolean membership result. To exercise the matching
algorithm offline, supply a snapshot such as
`{"match_type":"PREFIX","entries":["paused/"]}`. A plain array uses the
Catalog mode when supplied and exact matching otherwise. A snapshot with
a conflicting mode fails the test.

### Moving saved Playground requests to the current examples

Use the stable pipeline and case IDs to load the updated sample before
reapplying local edits. The CLI also recognizes the previous English labels.
Older request bodies may fail to match a route. Previous recordings need
their original policy and matching resource definitions to replay.

| Pipeline | Request fields and source of evidence |
|---|---|
| `bureau_check` | Use the application ID **and** applicant ID from the same application, plus `channel`, `requested_cents` and `term_months`. MySQL supplies the three-month count. Four inquiries clear this check, five trigger review, and an unmatched pair requests a report from the originating channel. |
| `card_velocity` | Use `card_token` instead of `subject`. Send the authorization request ID, amount in cents and currency. PostgreSQL counts declines in ten minutes, excluding approved and older attempts. |
| `city_payment` | Send `payment_id` and `city_code`. A missing pair in RisingWave puts payment on hold. A known pair with zero prior successes requests location verification. |
| `device_score` | Send `user_id` and `device_id`. Only Redis supplies the score. |
| `refund_velocity` | Use `customer_id` instead of `subject` and include the pending refund request ID, amount in cents and currency. ClickHouse counts prior requests only. |
| `export_data` | Send the employee ID in `subject` and the endpoint ID in `device_id`. The two HTTP checks are independent. |

## Find a language example

Choose a domain and follow its links below. Each [Registry](../spec/0.1/registry.md)
includes all [resource kinds](../spec/0.1/overall.md#resource-roles), all ten
Pipeline step types, both Ruleset modes and all three List matching modes.
Each domain also covers the four Feature forms, all nine aggregate methods,
both State writes, all five outcomes, public and internal reasons, and typed
Actions with and without `to`. These examples focus on common authoring choices.
See the specification for every optional field, operator and error.

### Action combinations by domain

Choose a row to stay in one domain. Each cell links to a Pipeline that
emits the Action. The four columns cover different decisions in that domain.

| Domain | Caller, no arguments | Caller with arguments | Destination, no arguments | Destination with arguments |
|---|---|---|---|---|
| [Risk](#risk-management) | [`PREPARE_RENEWAL`](../examples/policies/risk/pipelines/renewal.yaml) | [`REQUEST_PAYSLIPS`](../examples/policies/risk/pipelines/renewal.yaml) | [`COUNT_RENEWAL_REVIEW`](../examples/policies/risk/pipelines/renewal.yaml) | [`REVIEW_AFFORDABILITY`](../examples/policies/risk/pipelines/credit-admission.yaml) |
| [Fraud](#fraud-prevention) | [`BLOCK_TRANSFER`](../examples/policies/fraud/pipelines/beneficiary-transfer.yaml) | [`REVIEW_RECIPIENT`](../examples/policies/fraud/pipelines/beneficiary-transfer.yaml) | [`PROBE_IDENTITY_SERVICE`](../examples/policies/fraud/pipelines/beneficiary-transfer.yaml) | [`OPEN_MANUAL_REVIEW`](../examples/policies/fraud/pipelines/transfer-verification.yaml) |
| [Security](#security) | [`REQUEST_MANAGER_APPROVAL`](../examples/policies/security/pipelines/data-export.yaml) | [`REQUEST_SECURITY_APPROVAL`](../examples/policies/security/pipelines/data-export.yaml) | [`COUNT_ISOLATED_DOWNLOAD`](../examples/policies/security/pipelines/download.yaml) | [`OPEN_DOWNLOAD_REVIEW`](../examples/policies/security/pipelines/download.yaml) |
| [Agent governance](#agent-governance) | [`WAIT_FOR_TOKEN_BUDGET`](../examples/policies/agent-governance/pipelines/inference.yaml) | [`REDUCE_TOKEN_REQUEST`](../examples/policies/agent-governance/pipelines/inference.yaml) | [`PROBE_INFERENCE_POOL`](../examples/policies/agent-governance/pipelines/inference.yaml) | [`REQUEST_HUMAN_CONFIRMATION`](../examples/policies/agent-governance/pipelines/agent.yaml) |

In [renewal](../examples/policies/risk/pipelines/renewal.yaml), the caller
already has the contract and requested installment. On approval it gets
`PREPARE_RENEWAL` and the calculated ceiling in `set.max_installment_cents`.
If income cannot be verified, `REQUEST_PAYSLIPS` gives the caller a collection
period of six months. Incomplete guarantor data also puts the request on hold
but never asks the applicant for payslips.

A [destination](../examples/config/risk/resources.yaml) can count a renewal
review using the Action ID alone. Omit `params` on the intent. Declare `params: {}` on the destination in `resources.yaml`. The default
mode returns the intent. `SIMULATE` shows the planned delivery with empty
arguments. Only explicit dispatch sends it. See the
[Action guide](domains/actions/design.md) for the delivery envelope.

Run just your domain with `python3 -B examples/test/run.py test -p risk`.
Substitute `fraud`, `security` or `agent-governance` to switch domains.
The [coverage test](../packages/codel-cli/tests/fixtures.rs) follows imports
from each Registry separately.

In the [transfer review](../examples/policies/fraud/pipelines/transfer.yaml)
case, three settled amounts of 400, 500 and 600 yuan give a mean of 500,
a 95th percentile of 590 and a rounded population standard deviation of 82.
The [sample database](../examples/test/mock.py) also contains a failed
transfer and a settled transfer recorded after evaluation time. The status
filter excludes the first and `available_at` excludes the second. Only the
review row reads the percentile and standard deviation.

For the full operator and function reference, see
[expressions](../spec/0.1/expression.md#built-in-functions).

### Preview a credit review

Run this from the repository root. The selected case has monthly debt of
400001 cents and income of 1000000 cents. It reaches review before prediction.

```sh
data="$PWD/examples/test/risk/credit-admission"
codel execute -p examples/policies/risk -f "$data/request.json" \
  --fixture "$data/fixtures.json" --fixture-case "ratio just above forty percent" \
  --action-mode SIMULATE --resources examples/config/risk/resources.yaml
```

The [Pipeline](../examples/policies/risk/pipelines/credit-admission.yaml)
returns `REVIEW_AFFORDABILITY` with `applicant_id` and a numeric `debt_ratio`
of 0.400001. Its intent selects `affordability_review` through `to`.
The [resource settings](../examples/config/risk/resources.yaml) route that destination
to `review_http`. Simulation shows one planned delivery and sends nothing.
The Security fixture case `security review takes precedence` returns
`REQUEST_SECURITY_APPROVAL` with the approver role `DATA_SECURITY_OFFICER`
and a 30-minute expiry.
Its intent omits `to`, so its delivery plan is empty.

## Bind a file from object storage

The four domains run without cloud credentials. To use a remote List
in a policy with a string account ID, use `facts.account_id in list.watched_accounts`.
The [membership test](../spec/0.1/list.md#identity-and-binding) refers directly to
the List in the binding below. Store a JSON array of entries in the object.

```yaml
provider:
  - id: watchlist_json
    type: file
    driver: json
    path: s3://risk-data/watch.json
    lists:
      watched_accounts:
        description: "Watched accounts"
        key: {type: STRING, description: "Account ID"}
        match_type: EXACT
```

Set `AWS_REGION` and grant the host read access to that object. For a local
copy, change `path` to `watch.json` next to the resource file. See
[file locations](runtime/connectors.md#file-locations) for
other backends and the [executable example](../tests/runtime/files.py) for
a local object storage fixture.

## Kafka, Webhook and SMS delivery

In Decision, choose `corint / agent-governance` and **Model alert**. The
[agent pipeline](../examples/policies/agent-governance/pipelines/agent.yaml) returns `REVIEW`
at a risk score of 0.91. Open [the review decision](../examples/policies/agent-governance/pipelines/agent.yaml)
to see the two intents and [the delivery configuration](../examples/config/agent-governance/resources.yaml)
to see their three destinations. In Codel Playground, **Actions** shows the projected payload for each
destination. Local mode previews only. Docker mode sends a committed
decision to temporary Kafka and loopback HTTP receivers. Check receipt
IDs, timings and broker read-back separately from the policy outcome.
In `resources.yaml`, look for `request_human_confirmation` in `destinations` on
`agent_review_kafka` and `agent_review_http`. The notification route selects
`reviewer_sms_http`. The `agent_state_sqlite` provider stores `agent_counters` in SQLite.
The classifier and webhook both use `http`. The Model and Action references
select their respective request bodies. The review topic uses `mq` with
`driver: kafka`. See the [binding contract](runtime/resources.md#binding-contract). An Action without `to` only returns an intent.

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
  --action-mode SIMULATE --resources "examples/config/agent-governance/resources.yaml"
```

### Deliver locally without Decision

Use Docker and Python 3 for a self-contained run. The script starts temporary
loopback providers, then calls the Codel CLI with the same `resources.yaml`
used for the offline preview. No config generation or Decision server is needed.

```sh
cargo build --locked -p codel-cli --features kafka
python3 -B tests/runtime/agent_actions.py
```

The [exercise](../tests/runtime/agent_actions.py) starts a disposable Kafka
broker and local HTTP receivers. It prints the three envelopes and verifies
that a lost SMS acknowledgment causes only the SMS request to be retried.
The gateway accepts one notification and sends no real SMS. See the
[delivery and recovery walkthrough](domains/actions/design.md#agent-review-delivery)
for the gateway contract and retry keys. A second scenario authorizes a tool call
and verifies that submitting the same decision twice increments State once
and appends one Kafka record.

### Dispatch directly with Codel

A live dispatch contacts real providers. Set the following variables to
trusted test services before running the command. The SDK and CLI use
the same [resources](../examples/config/agent-governance/resources.yaml).

| Variable | Value |
|---|---|
| `CORINT_SCENARIO_QUOTA` | Writable SQLite file for the quota State |
| `CORINT_SCENARIO_CHECKS` | HTTP base URL for `/grants`, `/inspect`, `/classify` and model prediction paths |
| `CODEL_AGENT_KAFKA` | Bootstrap host and port for a trusted plaintext Kafka broker |
| `CODEL_AGENT_WEBHOOK` | Review service base URL, excluding `/webhooks/review` |
| `CODEL_AGENT_SMS` | SMS gateway base URL, excluding `/v1/sms` |

Create partition 0 for `agent.disclosure.review`, `agent.tool.events` and
`agent.quota.events`. Set `CODEL_JOURNAL` to a persistent SQLite file in a
private directory, separate from the State database. This example acts as
a host and supplies a unique `request_id` for each logical request. Omit
`--request-id` for standalone execution and use the returned `execution_id`
with `--execution-id` for status and recovery. Retain the original value for recovery. For an
HTTP retry, the host must recover the saved ID before dispatching again.

```sh
p=examples/policies/agent-governance
request_id=agent-review-17
codel execute -p "$p" --facts "$PWD/examples/test/agent-governance/actions/review.json" --as-of 1767225600 \
  --action-mode DISPATCH --resources "examples/config/agent-governance/resources.yaml" \
  --request-id "$request_id" --journal "${CODEL_JOURNAL:?set a journal path}"
codel action-status --journal "$CODEL_JOURNAL" --request-id "$request_id"
```

If the decision is committed and some deliveries are outstanding, restore
the affected providers and resume with the original journal and ID.

```sh
codel recover-actions --resources "examples/config/agent-governance/resources.yaml" \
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
| [Account takeover](../examples/policies/fraud/pipelines/account-takeover.yaml) · [`login`](../examples/test/fraud/account-takeover/request.json) | List, Feature, Ruleset | Check exact device IDs first, then blocked prefixes such as `emulator-`. Either hit skips the history query. Advance the clock one second to move a failure outside the ten-minute window. |
| [Fraud ring](../examples/policies/fraud/pipelines/fraud-ring.yaml) · [`payout.screen`](../examples/test/fraud/fraud-ring/request.json) | Graph, List, Feature | Compare two hops of account links, a shared payout instrument and distinct devices. Incomplete coverage prevents approval. |
| [Transfer verification](../examples/policies/fraud/pipelines/transfer-verification.yaml) · [`transfer.submit`](../examples/test/fraud/transfer-verification/request.json) | Model, Service | Only probabilities in `[0.80, 0.95)` trigger the POST. Simulate a timeout or a missing verification status. |
| [Resource access](../examples/policies/security/pipelines/resource-access.yaml) · [`document.read`](../examples/test/security/resource-access/request.json) | Service, List | A project mismatch skips the directory. A confidential document requires both a read grant and administrator membership. |
| [Data export](../examples/policies/security/pipelines/data-export.yaml) · [`customer.export`](../examples/test/security/data-export/request.json) | List, Service | Inspect the entire export before considering approvals. A truncated scan requires a rescan. |
| [Prompt injection](../examples/policies/agent-governance/pipelines/prompt-injection.yaml) · [`context.ingest`](../examples/test/agent-governance/prompt-injection/request.json) | List, Service, Model | Check the source and scan coverage before running inference. Even a low-risk result permits data extraction only. |
| [Purchase budget](../examples/policies/agent-governance/pipelines/purchase-budget.yaml) · [`purchase.submit`](../examples/test/agent-governance/purchase-budget/request.json) | List, Feature | Check the available balance. Compare pending confirmation, a one-cent excess and a missing budget. |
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
  --resources examples/config/fraud/resources.yaml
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
   per call key. Examples include `service.borrower_records.income`, `lookup.outstanding`,
   `feature.pending` and `commit`. A reply such as `{"error":"E_TIMEOUT"}`
   simulates a provider failure. For a Model, use a standalone error
   object to simulate failure. An object with other keys is a prediction.
   If the sole declared output is a STRING named `error`, the standalone
   object also represents a prediction. A missing reply fails the run.
   For row arrays the offline provider binds `timestamps` by logical source,
   for example `{"fund_reservations":"event_timestamp"}`. With a Catalog,
   the suite can omit this map. Any supplied value must match the Catalog.
3. Each entry in `cases` starts from the baseline. Give it a unique `name`,
   the ordered `calls` and either `expected` or `error`. Use `facts` to replace
   top-level fields and `responses` to replace whole replies. A case-specific
   `as_of` takes precedence over `--as-of` and the suite's Unix timestamp.
4. Use `calls: []` for a path that skips every provider. Parallel calls
   appear in declaration order. Optional `check_args` checks selected fields
   or an exact scalar argument. The [quota fixtures](../examples/test/agent-governance/fixtures.json)
   cover an exhausted task, a revision conflict and a failed commit.
   Each case starts with its own original State.

The [card velocity cases](../examples/test/fraud/card-velocity/fixtures.json)
distinguish an empty window (zero declines) from a failed query (an error).
The [login](../examples/test/fraud/login/fixtures.json) and
[application](../examples/test/fraud/application/fixtures.json) checks stop
when a graph is incomplete. The application keeps a defensive decline if a
future veto rule omits the reason. Both current rules set `vars.veto`.

For example, in the [transfer cases](../examples/test/fraud/transfer-verification/fixtures.json)
change the model probability from `0.80` to `0.79`. Both can approve, but
only the first needs a verification request. A change in calls can matter
even when the final outcome stays the same.

## Risk management

How much financial exposure is acceptable?

[Registry](../examples/policies/risk/registry.yaml) · [Input schema](../examples/policies/risk/input-schema.yaml) · [Resource configuration](../examples/config/risk/resources.yaml) · [Runnable cases](../examples/test/risk/cases.json)

- Follow [renewal screening](../examples/policies/risk/pipelines/renewal-screen.yaml) through consent, prefix and regex checks and the guarantor Graph. The [parent](../examples/policies/risk/pipelines/renewal.yaml) reads verified income only after `PASS`, then routes to increment or reset the review count.
- Compare [repayment scoring](../examples/policies/risk/rulesets/repayment-risk.yaml) with [outreach vetoes](../examples/policies/risk/rulesets/outreach-restrictions.yaml). [Credit limits](../examples/policies/risk/pipelines/credit-limit.yaml) use parallel reads and a Table. [Exposure](../examples/policies/risk/pipelines/exposure-control.yaml) calls Rules directly.
- Trace the [balance lookup and sum](../examples/policies/risk/features/balances.yaml), [repayment history](../examples/policies/risk/features/repayment.yaml), [payroll statistics and age](../examples/policies/risk/features/payroll.yaml) and [dependent debt expressions](../examples/policies/risk/features/debt.yaml).
- [Admission](../examples/policies/risk/pipelines/credit-admission.yaml) uses an exact List and a Model. Its [review Action](../examples/policies/risk/pipelines/credit-admission.yaml) routes to `affordability_review`. [Renewal](../examples/policies/risk/pipelines/renewal.yaml) returns a monthly ceiling in cents and a parameterless instruction to prepare the offer.

| Entry point | What to compare |
|---|---|
| [Loan renewal](../examples/policies/risk/pipelines/renewal.yaml) · [`loan.renew`](../examples/test/risk/renewal/request.json) | At a 550000-cent lower quartile, a monthly installment of 2200 yuan passes. One yuan more triggers review. Missing consent stops every provider call. See the [offline cases](../examples/test/risk/renewal/fixtures.json). |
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

[Registry](../examples/policies/fraud/registry.yaml) · [Input schema](../examples/policies/fraud/input-schema.yaml) · [Resource configuration](../examples/config/fraud/resources.yaml) · [Runnable cases](../examples/test/fraud/cases.json)

- [Payment](../examples/policies/fraud/pipelines/payment.yaml) routes to a child Pipeline and uses an `ALL` score. Compare [identity vetoes](../examples/policies/fraud/rulesets/identity-conflicts.yaml) and [exact and prefix device checks](../examples/policies/fraud/pipelines/account-takeover.yaml).
- [Beneficiary verification](../examples/policies/fraud/pipelines/beneficiary-transfer.yaml) checks both parties in parallel, calls a Rule with a regex List, then uses a Table and State. Compare [settled transfer history](../examples/policies/fraud/features/transfer.yaml) with [payment lookups, time and expressions](../examples/policies/fraud/features/payment.yaml).
- Inspect the [fraud ring Graph](../examples/policies/fraud/pipelines/fraud-ring.yaml) and [transfer Model](../examples/policies/fraud/pipelines/transfer-verification.yaml). [Recipient review](../examples/policies/fraud/actions/decisions.yaml) gives the caller a queue and priority. The challenge count stays in `set`. An identity outage triggers a service probe without sending account IDs. The [transfer review queue](../examples/policies/fraud/pipelines/transfer-verification.yaml) needs the transfer ID to open a case.

| Entry point | What to compare |
|---|---|
| [Beneficiary verification](../examples/policies/fraud/pipelines/beneficiary-transfer.yaml) · [`beneficiary.transfer`](../examples/test/fraud/beneficiary-transfer/request.json) | For sender `regular`, submit 1800 then 2000 yuan. The second challenge goes to review. A 500-yuan transfer clears the sender counter. See the [offline cases](../examples/test/fraud/beneficiary-transfer/fixtures.json). |
| [Account takeover](../examples/policies/fraud/pipelines/account-takeover.yaml) · [`login`](../examples/test/fraud/account-takeover/request.json) | A new device and five recent failures score 70 and trigger review. A blocked device declines before the history lookup. A new device alone puts the login on hold. |
| [Payment](../examples/policies/fraud/pipelines/payment.yaml) · [`payment.decide`](../examples/test/fraud/payment/request.json) | The [full walkthrough](guides/payment.md) combines online facts and an imported policy. The Ruleset scores 50 locally. The Pipeline returns `REVIEW` with `OPEN_REVIEW`. |
| [Transfer verification](../examples/policies/fraud/pipelines/transfer-verification.yaml) · [`transfer.submit`](../examples/test/fraud/transfer-verification/request.json) | At 0.80, call the identity Service. A pending check puts the transfer on hold. At 0.95, decline without calling the Service. |
| [Promotion abuse](../examples/policies/fraud/pipelines/promotion-abuse.yaml) · [`claim_coupon`](../examples/test/fraud/promotion-abuse/request.json) | Three accounts sharing a device trigger review. A repeat claim for the same campaign declines. |
| [Identity fraud](../examples/policies/fraud/pipelines/identity-fraud.yaml) · [`identity.verify`](../examples/test/fraud/identity-fraud/request.json) | Missing verification service results require review. A confirmed mismatch or revocation declines. |
| [Fraud ring](../examples/policies/fraud/pipelines/fraud-ring.yaml) · [`payout.screen`](../examples/test/fraud/fraud-ring/request.json) | If Graph coverage is incomplete, [verified links](../examples/config/fraud/resources.yaml) can still establish two confirmed neighbors. With a shared instrument that gives 90 points and declines. Otherwise incomplete coverage requires review. See the [cases](../examples/test/fraud/fraud-ring/fixtures.json). |

## Security

May this principal perform the requested operation on this resource?

[Registry](../examples/policies/security/registry.yaml) · [Input schema](../examples/policies/security/input-schema.yaml) · [Resource configuration](../examples/config/security/resources.yaml) · [Runnable cases](../examples/test/security/cases.json)

- Follow [export](../examples/policies/security/pipelines/export.yaml) into [parallel access checks](../examples/policies/security/pipelines/access.yaml). Compare the administrator List, export regex and network prefixes in the [security resources](../examples/config/security/resources.yaml).
- [Download screening](../examples/policies/security/pipelines/download.yaml) checks a session Graph, reads [usage and limits](../examples/policies/security/features/download.yaml), applies a Table and scores Model and history signals with [`ALL`](../examples/policies/security/rulesets/download.yaml). The route increments or resets the alert count. Compare [change authority](../examples/policies/security/rulesets/change-authority.yaml) for `VETO`.
- [Export approval](../examples/policies/security/actions/data-export.yaml) selects the approver role and expiry. An isolated download returns a counter intent without sending the account or device. It leaves the alert streak unchanged. [Download review](../examples/policies/security/pipelines/download.yaml) sends the escalation flag to the review queue when dispatched.

| Entry point | What to compare |
|---|---|
| [Download screening](../examples/policies/security/pipelines/download.yaml) · [`download.check`](../examples/test/security/download/request.json) | An isolated session declines before the Model runs. For `staff`, 400 MB triggers review and 601 MB exceeds the remaining quota. See the [offline cases](../examples/test/security/download/fixtures.json). |
| [Resource access](../examples/policies/security/pipelines/resource-access.yaml) · [`document.read`](../examples/test/security/resource-access/request.json) | A security administrator still needs the correct project and a document grant. |
| [Data export](../examples/policies/security/pipelines/data-export.yaml) · [`customer.export`](../examples/test/security/data-export/request.json) | Re-evaluate after each required approval. No approval overrides the hard record limit. |
| [Privileged operation](../examples/policies/security/pipelines/privileged-operation.yaml) · [`admin.role_change`](../examples/test/security/privileged-operation/request.json) | An independent approver and a current grant are mandatory. Authentication aged 300 seconds requires a fresh challenge. |
| [Data protection](../examples/policies/security/pipelines/data-protection.yaml) · [`support.respond`](../examples/test/security/data-protection/request.json) | Mask personal data and inspect the final response again. A secret or incomplete scan blocks delivery. |

## State across the four policy sets

Each row describes a value the policy maintains at [decision commit](../spec/0.1/state.md#commit-and-retries).
A skipped classification leaves the previous streak intact. The escalation
thresholds are examples of policy choices.

| State | Key | When it changes |
|---|---|---|
| [`renewal_flags`](../examples/policies/risk/pipelines/renewal.yaml) | Borrower | A referral increments the streak. At two or more, `set.escalate_review` is true. Approval resets it. |
| [`payee_challenges`](../examples/policies/fraud/pipelines/beneficiary-transfer.yaml) | Sender | A flagged transfer increments the streak. The second sends the case to review. A normal transfer resets it. |
| [`download_flags`](../examples/policies/security/pipelines/download.yaml) | Account | A scored alert increments the streak. From the second alert, `OPEN_DOWNLOAD_REVIEW` carries `escalate: true`. A normal download resets it. |
| [`strikes`](../examples/policies/agent-governance/pipelines/ingest.yaml) | Author | A flagged inspection increments the streak, including on the third strike that declines the submission. A clean inspection resets it. |
| [`calls`](../examples/policies/agent-governance/pipelines/quota.yaml) | Task | Each authorization consumes one of two calls. Exhaustion returns `HOLD` without a write. A later tool failure does not refund the call. |

For `agent.reserve`, `reserved` is the number of authorizations consumed.
Use a distinct task ID for a new allowance. The host handles duplicate
requests and reconciles uncertain commits before retrying.

## Agent governance

Does this exact action fit the delegated task, budget and data boundaries?

[Registry](../examples/policies/agent-governance/registry.yaml) · [Input schema](../examples/policies/agent-governance/input-schema.yaml) · [Resource configuration](../examples/config/agent-governance/resources.yaml) · [Runnable cases](../examples/test/agent-governance/cases.json)

- [Inference allocation](../examples/policies/agent-governance/pipelines/inference.yaml) checks tenant prefixes and model patterns, then calls [parallel pool probes](../examples/policies/agent-governance/pipelines/pool-health.yaml). [Usage Features](../examples/policies/agent-governance/features/inference.yaml) feed the Table and [`ALL` score](../examples/policies/agent-governance/rulesets/inference.yaml). Compare [delegation vetoes](../examples/policies/agent-governance/rulesets/delegation-bounds.yaml).
- [Purchase checks](../examples/policies/agent-governance/pipelines/purchase-budget.yaml) check vendor membership and read the ledger balance. [Quota](../examples/policies/agent-governance/pipelines/quota.yaml) increments State only on authorization. [Ingestion](../examples/policies/agent-governance/pipelines/ingest.yaml) combines a Service, Graph, Model and Rule.
- Compare [caller guidance](../examples/policies/agent-governance/actions/inference.yaml) with the [review and notification destinations](../examples/policies/agent-governance/pipelines/agent.yaml).

| Entry point | What to compare |
|---|---|
| [Inference allocation](../examples/policies/agent-governance/pipelines/inference.yaml) · [`inference.allocate`](../examples/test/agent-governance/inference/request.json) | A request for 4000 tokens fits the weekly budget but triggers review. One more token on the small model returns `max_tokens: 4000`. An exhausted budget requires waiting. The large model runs out of capacity first and requests a pool probe. See the [offline cases](../examples/test/agent-governance/inference/fixtures.json). |
| [Tool call](../examples/policies/agent-governance/pipelines/tool-call.yaml) · [`tool.authorize`](../examples/test/agent-governance/tool-call/request.json) | A user confirmation cannot expand the delegated scope. |
| [Purchase budget](../examples/policies/agent-governance/pipelines/purchase-budget.yaml) · [`purchase.submit`](../examples/test/agent-governance/purchase-budget/request.json) | The host receives `SUBMIT_PURCHASE` at the confirmed limit and must recheck funds when reserving. One cent more is denied. |
| [Data transfer](../examples/policies/agent-governance/pipelines/data-transfer.yaml) · [`email.send_external`](../examples/test/agent-governance/data-transfer/request.json) | A clean scan of a summary cannot release a confidential source. |
| [Delegation](../examples/policies/agent-governance/pipelines/delegation.yaml) · [`agent.delegate`](../examples/test/agent-governance/delegation/request.json) | The requested permissions must be a nonempty `subset` of the parent grant. `intersects` rejects credentials export and role grants even when the parent holds them. Also check lifetime and delegation depth. |
| [Prompt injection](../examples/policies/agent-governance/pipelines/prompt-injection.yaml) · [`context.ingest`](../examples/test/agent-governance/prompt-injection/request.json) | Suspicious material is isolated for review. Even accepted text can only be used as untrusted data. |
| [Knowledge ingestion](../examples/policies/agent-governance/pipelines/ingest.yaml) · [`knowledge.ingest`](../examples/test/agent-governance/knowledge-ingestion/request.json) | Incomplete scan or Graph coverage requires review. The third flag since the last clean submission triggers a decline. A clean submission resets State. |
| [Task boundary](../examples/policies/agent-governance/pipelines/task-boundary.yaml) · [`task.step`](../examples/test/agent-governance/task-boundary/request.json) | Drafting a report is in scope. Emailing it is denied. An eligible step pauses when the task exhausts its budget. |

### Knowledge ingestion across requests

The [Pipeline](../examples/policies/agent-governance/pipelines/ingest.yaml)
checks `document_scan.inspect` and `author_network` for complete coverage.
If the [Rule](../examples/policies/agent-governance/rules/flagged.yaml)
finds a detector hit or at least two linked accounts, the Pipeline records
one strike at decision commit. Otherwise it calls `submission_moderation`.
A prediction timeout sends the submission to review and leaves the streak
unchanged. A provider error that aborts evaluation also leaves it unchanged.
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
| 2026-12-26 | Document Playground case coverage and how to verify Action deliveries. |
| 2026-12-23 | Keep the four business domains in the examples and move Redis lookup coverage to the runtime tests. |
| 2026-12-22 | Document case ID conflicts and validation of legacy coverage labels. |
| 2026-12-22 | Describe stable case IDs for scenario scripts and coverage. |
| 2026-12-20 | Describe isolated database modes and migration. |
| 2026-12-19 | Reference the object storage List directly in the membership test. |
| 2026-12-18 | Use direct List membership, Model and Graph steps, and inline destination intents. |
| 2026-12-18 | Document the policy-owned counters and the purchase balance lookup. |
| 2026-12-18 | Show direct Service calls and a timeout case. |
| 2026-12-18 | Identify resource configuration in all four domains and in Decision Studio. |
| 2026-12-18 | Identify the Resource Catalog in Decision Studio and the CLI. |
| 2026-12-18 | Show how to check Catalog YAML and resource formatting. |
| 2026-12-18 | Map each Action combination to a runnable Pipeline in every domain. |
| 2026-12-18 | Show a Feature source in the grouped Risk catalog. |
| 2026-12-18 | Index core language examples and boundary cases within each domain. |
| 2026-12-18 | Exercise Redis scalar, hash and JSON reads in one policy. |
| 2026-12-18 | Map language constructs to domain examples and compare typed Action delivery. |
| 2026-12-18 | Run a composite Redis lookup with a hash and a scalar. |
| 2026-12-18 | Show how the balance queries select columns and filter rows. |
| 2026-12-18 | Use the home catalog directly for validation. |
| 2026-12-18 | Route HTTP predictions by model path. |
| 2026-12-18 | Distinguish provider, resource and operation IDs in the four example domains. |
| 2026-12-18 | Explain first-use SQL connections and full versus single-provider schema checks. |
| 2026-12-18 | Check the aggregate contract for account reservations. |
| 2026-12-17 | Look up reservation fields by their descriptions. |
| 2026-12-17 | Show the Feature source and capability used by the Risk example. |
| 2026-12-17 | Move local Feature queries to SQLite and cover trusted customer lookups. |
| 2026-12-17 | Explain how to inspect an asset and its local resource configuration in Decision Studio. |
