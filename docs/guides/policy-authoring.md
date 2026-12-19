# Write and modify Codel policies

## Audience

Developers writing their first Codel policy or changing a decision in an
existing application. You can follow both examples with a text editor.

## Feature Overview

You'll change a batch-size threshold in a single file, then add a pricing
tier to a policy split across files. The first example shows how a Rule
affects a decision. The second shows why the order of Rules matters even
when every file is valid YAML.

The [domain policies](../examples.md#domain-policies) show how to
route several operations through one Registry. Check `examples/policies/<domain>/input-schema.yaml`
and the route guards in `registry.yaml`. Keep the corresponding Studio presets
in `examples/test/<domain>/cases.json` and the offline requests in sync.
Check the units of each field before reusing an expression.

## Steps

### 1. Write a batch review policy

Copy the two YAML blocks from the [minimal policy](../../spec/0.1/overall.md#minimal-policy)
into separate files. Save the policy as `triage.yaml` and its request
schema as `input-schema.yaml`. Keep `codel` next to `registry` in the policy.
It selects the language for the entire policy. The application supplies a request such
as `{"batch_size": 100}`. The policy reads it through `facts.batch_size`.

Follow that request through `triage.yaml`.

1. The Registry selects the `triage` Pipeline.
2. The Pipeline starts at the step with ID `check`, which calls the Rule
   `large_batch`. Its condition includes 100, so the Rule matches.
3. The Pipeline reads `results.check.matched` and returns `REVIEW`.
   A smaller batch reaches the default row and returns `PASS`.

Suppose batches of exactly 100 can now pass. Change just the Rule condition.

```diff
-  when: facts.batch_size >= 100
+  when: facts.batch_size > 100
```

Check three sizes by hand. A batch of 99 still passes, 100 now passes and
101 still goes to review. A request without `batch_size` fails input
validation before the Registry runs.

### 2. Follow the names across files

Split `triage.yaml` into three source files under a single root. Move the
existing resource bodies without changing their IDs or references. Keep
the request schema alongside the Registry.

```text
batch/
  input-schema.yaml
  registry.yaml
  pipelines/triage.yaml
  rules/large-batch.yaml
```

Use `batch/` as the root and `registry.yaml` as the entry. Keep
`codel: "0.1"` in `registry.yaml` only. The Pipeline and Rule inherit it.

| File | Import mapping | Resource |
|---|---|---|
| `registry.yaml` | `import: {pipelines: [pipelines/triage.yaml]}` | `registry` targeting `triage` |
| `pipelines/triage.yaml` | `import: {rules: [rules/large-batch.yaml]}` | `pipeline` calling `large_batch` |
| `rules/large-batch.yaml` | Omit `import` | `rule` with ID `large_batch` |

The Pipeline uses `rules/large-batch.yaml` even inside `pipelines/`.
Paths are [relative to the root](../../spec/0.1/import.md#3-paths-and-resource-identity).
Using `../rules/large-batch.yaml` is invalid. If only the Registry imports
the Rule, the Pipeline fails with `E_IMPORT_REQUIRED`. You can also put
the imports in a [separate header](../../spec/0.1/import.md#separate-import-header).

Choose a stable [resource ID](../../spec/0.1/overall.md#document-and-resource-constraints)
for each declaration. A team can change the display `name` from "Large batch"
to "Review large batches" without touching the selector `rule: large_batch`.
Omit `name` and `description` when the ID explains the resource clearly.
Changing an ID or path requires updating its references.

| Rename | Update | Preserve |
|---|---|---|
| Step `check` | Local `id`, incoming edges and `results.check.matched` | `rule: large_batch` |
| Rule `large_batch` | Definition, step selectors and Ruleset lists | Local step IDs, result reads and filenames |
| File `rules/large-batch.yaml` | Direct import paths from every caller | All IDs and result reads |

A Service step also controls its default `service.<step_id>` path.
Follow [explicit outputs](../../spec/0.1/service.md#service-invocation-in-a-pipeline)
before renaming references. Review string literals separately from expressions.

### 3. Add a pricing tier

Work in a copy of the [Risk policy](../../examples/policies/risk/).
Start by [tracing a grade B quote](../getting-started.md). Keep the
[request contract](../../examples/policies/risk/input-schema.yaml),
[request](../../examples/test/risk/risk-pricing/request.json) and
[expected result](../../examples/test/risk/risk-pricing/expected.json) together. The base Rule
writes a rate to `vars.rate_bps`. A later Rule adds 100 basis points for
terms longer than 12 months.

Suppose grade C should receive a base rate of 700 basis points (7%) for
the same terms as grades A and B. At 24 months, the premium should bring
the quote to 800 basis points (8%).

Add `rules/grade-c-rate.yaml` under the scenario root. It inherits the
language version from the [pricing Registry](../../examples/policies/risk/registry.yaml).

```yaml
rule:
  id: grade_c_rate
  name: "Set the grade C base rate"
  when:
    all:
      - facts.grade == "C"
      - facts.term_months in [6, 12, 24]
  set:
    vars.rate_bps: 700
```

In [price-offer.yaml](../../examples/policies/risk/rulesets/price-offer.yaml)
make both changes.

```diff
   rules:
     - rules/grade-a-rate.yaml
     - rules/grade-b-rate.yaml
+    - rules/grade-c-rate.yaml
     - rules/term-premium.yaml
@@
   rules:
     - grade_a_rate
     - grade_b_rate
+    - grade_c_rate
     - rate_term_premium
```

Put the writer before the reader. The [premium Rule](../../examples/policies/risk/rules/term-premium.yaml)
depends on a base rate, so check `vars.rate_bps != null` if the base-rate
Rules can all miss. See [variable availability](../../spec/0.1/context.md#availability-at-a-read).

The first insertion establishes the direct import. The second controls
execution. Appending the ID after `rate_term_premium` would yield 700 at
24 months because the premium would see no rate. Keep the existing
conclusion and Pipeline because they already handle any assigned rate.

## Inputs and Outputs

Try this request against the original and edited policies.

```json
{"operation": "credit.rate", "grade": "C", "term_months": 24}
```

The original policy declines. In the edited policy, the new Rule assigns
700 and the premium raises it to 800. The Pipeline returns `rate_bps`
and requests `PRESENT_QUOTE` on approval. A decline returns neither.

| Grade | Months | Original | Edited |
|---|---|---|---|
| C | 6 or 12 | Decline | Approve at 700 |
| C | 24 | Decline | Approve at 800 |
| C | 18 | Decline | Decline |
| B | 24 | Approve at 650 | Approve at 650 |
| A | 12 | Approve at 400 | Approve at 400 |

The 18-month case catches an overly broad grade C condition. The A and B
cases check that existing customers still receive the same quotes.

## Naming declarations and collections

Follow the [language naming rules](../../spec/0.1/overall.md#declaration-and-collection-names)
when writing a policy. Use the shape of a field to distinguish a declaration
from a reference. For example, a Pipeline selects a Service operation from the Catalog
and a Ruleset lists the IDs of existing Rules.

| Purpose | Current syntax | Migration |
|---|---|---|
| Declare Pipeline steps | `pipeline.step` | Rename `steps` and preserve step IDs and `next` targets. |
| Define branches in a router | `step.route` | Rename `routes` and keep the final default branch last. |
| Define decision table rows | `table.inputs`, `outputs`, `rows`, `default` | Put input tests before output values in each row. Keep the fallback separate. |
| Declare providers in `bindings.yaml` | `provider` | Convert the `providers` map to a list and move each key into `id`. |
| Refer to a Service | `service: product_catalog.stock` | Use the Catalog asset and operation directly. |
| Import files or reference IDs | `import.rules`, `ruleset.rules`, `access.operations` | Keep the plural keys and the original items. |
| Supply data or return results | `params`, `fields`, `results`, `reasons`, `actions` | Keep the existing names and value types. |

Call a [Service](../../spec/0.1/service.md) directly. Move any default
arguments used by a former declaration into each step that needs them.
Remove the declaration and its import. Guard each field with a null
check or check the call status before using the response.

```yaml
step:
  - id: check
    service: product_catalog.stock
    params: {item: "${facts.item}"}
    next: end
decision:
  - when: results.check.status != "COMPLETED"
    results: {outcome: REVIEW}
  - when: service.check.available
    results: {outcome: APPROVE}
  - default: true
    results: {outcome: DECLINE}
```

A failed lookup gives no evidence of stock availability. Keep a separate
branch for an unavailable service. In a parallel group, check each member
when one result is useful on its own. Check the group when all are needed.

Check `codel catalog describe product_catalog` against the deployment's
[Resource Catalog](../architecture.md#resource-catalog). Use the ID and
allowed operations from that snapshot. If a required capability is missing,
report the dependency to the operator. Keep credentials and connector
configuration out of policy changes.

The operator supplies the following binding for this example. The host
resolves `INVENTORY_URL` when it opens the connection.

```yaml
provider:
  - id: inventory_http
    type: http
    url: '${INVENTORY_URL}'
    access:
      operations: [stock]
    services:
      product_catalog:
        description: "Current inventory"
        operations:
          stock:
            method: GET
            path: /stock/{item}
            description: "Check stock availability"
            params:
              item: {type: STRING, description: "Item ID"}
            response:
              available: {type: BOOLEAN, description: "An item is in stock"}
```

See [provider configuration](../architecture.md#provider-configuration). Keep
`operation: SET` and `operation: INCREMENT` as scalar values on State steps.
Run `codel fmt` on the policy. Use `codel compile --catalog catalog.json`
and `codel test --catalog catalog.json` with an exported snapshot if available.

## Generate from a Resource Catalog

Give the agent the business rules, the input schema, the versioned
specification and a Resource Catalog for the intended deployment. Operators
maintain the [Resource Bindings](../architecture.md#resource-bindings) that
connect each logical ID to its provider. Start with the [matching rules](../../spec/0.1/contracts.md). For each external read
or delivery, select the group for that declaration and read the entry
under its exact logical ID. Inspect `state_stores` for write access and
`destinations` for Action parameters. Check column
units, key types, operation parameters, Model inputs and output names
before writing expressions. Declare only parameterized return intents. Delivery intents take their signature from `destinations`.

For example, `borrower_profiles` in the [Risk Resource Catalog](../examples.md#domain-policies)
expects `where: subject == facts.subject` with a string `subject`. Read `credit_points` with an
explicit `field` when the local Feature has a different ID. Use
`loan_repayments` for a maximum over a history window. Run
`codel compile -p POLICY --catalog SNAPSHOT`. Treat `E_BINDING` as a failed check. Report the affected asset ID and
the missing or incompatible constraint to the operator.
Do not guess at missing names or units.

In the Risk example the Pipeline calls `service: borrower_records.credit`
using the Catalog ID followed by the operation. The provider ID
`scenario_http` stays in the host configuration.

## Choosing a resource

Start with the question the policy needs to answer. If the request already
contains a verified value, read it directly from `facts`.

| What does the policy need? | Use | Example |
|---|---|---|
| An input supplied with the request | [`facts`](../../spec/0.1/context.md#facts-and-results) | Read the requested purchase amount. |
| An intermediate value shared within this request | [`vars`](../../spec/0.1/context.md#request-variables) | Save a quoted rate for a later Rule. |
| A calculated value, such as a windowed count | [Feature](../../spec/0.1/feature.md) | Count failed logins in the last ten minutes. |
| An existing attribute selected by key | [Feature lookup](../../spec/0.1/feature.md#lookup) | Look up a customer's risk tier. |
| A membership test | [List](../../spec/0.1/list.md) | Check whether a device is blocked. |
| A prediction from a bound model | [Model](../../spec/0.1/model.md) | Estimate the probability of fraud. |
| A count of distinct entities reached through a relation | [Graph](../../spec/0.1/graph.md) | Count blocked accounts within two hops, after checking coverage. |
| An operation at a specific Pipeline step | [Service](../../spec/0.1/service.md) | Submit a document for inspection and read the response. |
| A value the policy maintains across requests | [State](#when-to-use-state) | Count tool calls authorized for a task. |
| A follow-up action | [Write an intent](../../spec/0.1/action.md) in `results.actions` | Use `to` for a catalog [destination](../domains/actions/design.md). Include `params` only for arguments the handler needs. |

Keep a value in `results.set` if it would still be useful without the Action.
For example, a renewal ceiling remains useful to the caller. The number
of payslips to collect belongs to the collection request. A remote handler
may need a transfer ID that the local caller already has. A fixed counter
needs no business fields. Compare [all four combinations](../examples.md#action-combinations-by-domain).

Use one decision policy per example. Put business request fields in
`facts`, declare external resources in their own files and import them
where referenced. Put synthetic replies, call assertions and named cases
in the [offline suite](../examples.md#run-the-examples-locally).
Use trusted bindings for real providers. Keep the same Registry, Pipeline
and input contract in both environments. A policy using only request
facts needs no mock providers.

The [payment policy](payment.md) uses a Feature,
a List and a Service to prepare a decision.
The [purchase budget policy](../../examples/policies/agent-governance/pipelines/purchase-budget.yaml)
reads the amount from `facts` and looks up the available balance by
`budget_id`. The host handles `SUBMIT_PURCHASE` and rechecks the
balance in the transaction that reserves funds.

### Changing a threshold or a window

The [login rules](../../examples/policies/fraud/rules/account-takeover.yaml)
read `facts.new_device` from the host and compare `feature.failures_10m`
with five. The host identifies new devices. The policy defines
[which login attempts count](../../examples/policies/fraud/features/failures-10m.yaml).
This [division of responsibility](../architecture.md#when-are-request-facts-enough)
determines what an author or agent can change in the policy alone.

**Raise the threshold from five failures to six.** Update the `velocity`
Rule condition and display name. Keep the Feature unchanged. For a known,
unblocked device, five failures should now produce `APPROVE`. Six should
still trigger `REVIEW` and `CHALLENGE_LOGIN`.

**Extend the window from ten minutes to 30.** Check that the provider
can supply 30 minutes of history. Define `failures_30m` with a `30m` window
and update both the Rule and the [Pipeline](../../examples/policies/fraud/pipelines/account-takeover.yaml)
that returns the count. Keep the original Feature if other callers need
it. In the [offline cases](../../examples/test/fraud/account-takeover/fixtures.json),
check the requested window and the returned count with failures exactly
30 minutes old and one second older. See [time windows](../../spec/0.1/feature.md#time-windows).

If the host supplies only a ten-minute count, a threshold change still
fits in the Rule. A 30-minute count needs additional evidence. Ask the
data owner for the new metric or use an approved source of login events.
Renaming the input field cannot recover the missing twenty minutes.

### Map a Feature to a stored value

Find an entry with `lookup` under `feature_sources` in the
[Resource Catalog](../architecture.md#resource-catalog). Use its ID for `from` and
give the result a local `id`. Read `lookup.keys` and supply one
equality for each key. For a composite key, put the predicates in `where.all`.
Match components by name. The [Redis example](../examples.md#redis-composite-lookup)
shows two queries with the same keys in different predicate orders.
Check types and units in the entry’s `fields` or `value`. Keep physical table
names, Redis prefixes and connections in bindings.

```yaml
feature:
  - id: credit_points
    from: borrower_profiles
    lookup:
      where: subject == facts.subject
  - id: trust_score
    from: customer_profiles
    lookup:
      where:
        all:
          - customer == facts.customer
          - region == facts.region
      field: score
```

The first query reads the column matching its ID. The second gives the
stored `score` a different name. Use the same convention for a Redis hash
member, a top-level JSON member or a numeric aggregate. For an entry
with `value`, omit `field`. See the [result shapes](../../spec/0.1/contracts.md#feature).
See [Lookup](../../spec/0.1/feature.md#lookup) for parameter rules.

### Referencing Catalog resources

Use `facts.device in list.blocked_devices` for membership. The binding
selects the mode. Use separate published names for different matching modes.
For a prediction or graph traversal, add a Pipeline step with a local ID.
Each executed step issues a call. Put expensive calls after eligibility checks
and use a parallel group only for independent reads. For example, this
fragment uses two entries in the [risk bindings](../../examples/config/risk/bindings.yaml).

```yaml
- id: assess
  parallel:
    - id: risk
      model: affordability_risk
      params:
        monthly_income: "${facts.income_cents}"
        projected_debt: "${facts.debt_cents}"
    - id: links
      graph: guarantor_links
      start: facts.subject
      hops: 2
  next: end
```

Test `results.assess.status == "COMPLETED"` before using both outputs.
Check `graph.links.complete` before reading `graph.links.count`.
See [parallel reads](../../spec/0.1/pipeline.md#25-parallel-reads)
for independent failures. A rule can reuse the prediction
`model.risk.probability` without a second call.

### When to use State

Keep a stable ID and a fact key for each counter. Omit `value_type` when the store allows one type. See [State declarations](../../spec/0.1/state.md#declaration).

Use State for a value the policy owns across requests when the change
should take effect as soon as the decision commits. Ask whether the
value should still change if the caller never acts on the decision.

| Choice | What it holds | Lifetime and updates |
|---|---|---|
| [`vars`](../../spec/0.1/context.md#request-variables) | An intermediate value | Rules, Tables and Service steps can write it during one request. |
| [Feature](../../spec/0.1/feature.md) | A value calculated or looked up by the policy | The first read determines the value for this request. Use a [temporal Feature](../../spec/0.1/feature.md#temporal) for elapsed time. |
| [State](../../spec/0.1/state.md) | A record shared by requests using the same key in the same scope | State steps stage writes. A successful commit makes them visible to subsequent requests. |
| Cache | A copy of a previous result | The host can reuse it within the resource's freshness rules. Policies cannot write cache entries directly. |

Suppose a user fails twice, signs in successfully, then fails again, all
within ten minutes. Once the history includes all four attempts, the
[ten-minute Feature](../../examples/policies/fraud/features/failures-10m.yaml)
counts **three** failures. A State counter that increments on failure and
resets to zero on success holds **one**. If an authoritative event history
already provides the streak, read it with a Feature. For a policy-owned
streak, specify the key, which evaluations count and which reset it.
An incomplete check can leave the streak unchanged.

The [quota policy](../../examples/policies/agent-governance/pipelines/quota.yaml)
charges one slot per authorization, even if the tool fails later. Two
requests can observe the last slot. Only one can commit against that
revision. A conflict requires a fresh evaluation. Reconcile an unknown
[commit outcome](../../spec/0.1/state.md#commit-and-retries) before retrying.
The host must deduplicate retries and manage key retention. For a quota
based on completed calls, query the tool's usage ledger instead.

Evicting a cached result means the next lookup may need to query the
source again. Resetting the State counter changes what the next decision
will observe. For example, a [List's `cache_ttl`](../../spec/0.1/list.md#refresh-rules)
limits how long a membership result can be reused. It has no effect on
the lifetime of a State record.

A cache has no resource declaration of its own.

If you change a State ID, provider or key type, check which [record](../../spec/0.1/state.md#declaration)
the new policy will address. Plan a data migration if the policy must
retain existing values.

For a cooldown measured from the latest change, supply that timestamp
separately. A [temporal Feature](../../spec/0.1/feature.md#temporal)
using `TIME_SINCE` measures from the earliest match.

### Inspecting text with a Service and a Model

The [knowledge ingestion policy](../../examples/policies/agent-governance/pipelines/ingest.yaml)
uses `service: document_scan.inspect`
to scan text, a Graph to check related accounts and a Model to classify
the submission. It updates State only after both coverage checks succeed.

Place
access checks before the [scan step](../../examples/policies/agent-governance/pipelines/ingest.yaml).
Check the call status, then `complete` before acting on `matched`. The [typed response example](../../spec/0.1/service.md#text-inspection)
shows how to send incomplete scans to review. See [provider configuration](../architecture.md#provider-configuration)
for the corresponding host changes.

When changing a [Model binding](../../spec/0.1/model.md#input-dependencies),
check every parameter and declared output against the new binding,
including fields that no Rule reads.

## Choosing a value

Use double quotes for single-line text such as `name: "Review a batch"`
and `vars.label: "hello"`. Use YAML blocks for multiline text.
Keep IDs, references and enums such as
`id: triage`, `rule: large_batch` and `outcome: REVIEW` bare.
Write enums in uppercase. Compare them as strings in expressions, e.g.
`when: results.risk.signal == "REVIEW"`. The `all:` condition key stays
lowercase even when the Ruleset uses `mode: ALL`.
`"100"` is text, while `100` is a number.

If [YAML punctuation](../../spec/0.1/overall.md#writing-strings) splits a
string, quote the whole value. For example, a Table row can use
`- [">= 700", "*", APPROVE]`. A comparison such as `when: facts.score >= 700`
can stay plain. The [pricing Table](../../examples/policies/risk/tables/pricing.yaml)
shows a description containing a colon and a row with a wildcard.

`codel compile` and `codel lint` report `prefer_double_quotes` when a
single-quoted string protects special punctuation. The suggestion includes
the outer quotes and escapes. If YAML parsing fails first, look for the
line and column in the validation error. Run `codel fmt --check` to preview
affected files and `codel fmt` to repair recoverable one-line values.
Recompile afterward. A trailing comment such as `name: Batch #1` remains a
comment. Write `name: "Batch #1"` explicitly to include the number in the name.

Write a condition directly, for example `when: facts.amount > 100`.
Use `${...}` to compute a value. Suppose the request carries integer
`amount` equal to 120.

```yaml
set:
  vars.amount: ${facts.amount}
  vars.limit: "${facts.amount * 3}"
  vars.message: "Amount: ${facts.amount}"
```

The first two assignments store integers 120 and 360. The third stores
the string `"Amount: 120"`. A bare `facts.amount` in a value field would
store the path as text. To display the literal text `${facts.amount}`,
write `"$${facts.amount}"`.

For a multiline message, use a [YAML block](../../spec/0.1/overall.md#writing-strings).
This example keeps the line break between the two lines and omits the
final newline. Change `|-` to `|` to keep it.

```yaml
set:
  vars.message: |-
    Your request is under review.
    Amount: ${facts.amount}
```

In a flow mapping, quote the expression as in
`set: {vars.amount: "${facts.amount}"}`. YAML quoting preserves the
expression's result type. The [same value rules](../../spec/0.1/expression.md#value-expressions-and-interpolation)
apply to Service parameters, State writes and returned fields. A field
that requires a path, such as a State key, still takes `facts.id` directly.

The [payment example](../../examples/policies/fraud/pipelines/prepare-payment.yaml)
guards a Service step with `when`. A skipped step leaves the previous
output untouched. Store the whole response at `vars.review_note` and use
`vars.review_note.text != null` to check that the field is present
and non-null. The application binds the Service address and credentials.

Write each [step](../../spec/0.1/pipeline.md#2-supported-steps) directly in
`pipeline.step`. For example, `- {id: check, rule: large_batch, next: end}` calls the
Rule and then evaluates the Pipeline decision. Add a display `name` if it
helps explain the call. Keep the reserved target `end` lowercase.

The compiler starts at the only step with no incoming edges. Follow
`next` to trace the flow, even if steps appear in a different file order.
For a [branch](../../examples/policies/fraud/pipelines/payment.yaml),
put `next` on each route and finish with `- {default: true, next: risk_check}`.
Use distinct step IDs when calling the same resource twice. Each call has
its own `results.<step_id>` entry if reached.

For a [decision without steps](../../examples/policies/fraud/pipelines/unhandled.yaml)
omit `step`. Use a final default even for a single outcome.

## Choosing a built-in function

Use the [function reference](../../spec/0.1/expression.md#built-in-functions)
to check the argument and result types. For example, a five-cent amount
split in two gives `2.5`. Choose `floor` for a two-cent upper bound or
`round` for a three-cent nearest share. Decide where any remaining cent
goes before writing a budget or emitting an Action.

The [delegation example](../../examples/policies/agent-governance/rules/untrusted-chain.yaml)
rejects empty requests and checks every requested permission against
the verified parent grant. For `["read", "delete"]` and `["read"]`,
`intersects` succeeds but `subset` fails. Use `intersects` to detect
a shared risk signal. Use `subset` to check a whole grant.

For [text screening](../../examples/policies/agent-governance/pipelines/prompt-injection.yaml),
test `length(trim(facts.text)) > 0` before calling the scanner. Pass the
original text to the scanner. For an optional field, put `exists(facts.text)`
first in the same `all` group.

### Migrating existing expressions

- Replace helper Rules that only cap a value with `min` or `max` at the
  point of use. Keep a separate Rule if its hit, reason or score matters.
- Review numeric Feature outputs. `ceil`, `floor` and `round` now produce
  exact integers and fail on overflow. Mixed `min` and `max` calls return
  a number regardless of the selected operand. Verify downstream types
  and update replay baselines when those representations change.
- The delegation example now takes `parent_permissions` and
  `requested_permissions` instead of a precomputed `scope_subset` flag.
  Derive the parent array from verified grants for the same resource.
  Supply exact permission IDs. Wildcards have no special meaning.

## Working with optional data

Suppose a request can carry a list of roles. Add a field to the request
schema's `fields` map.

```yaml
roles:
  type: ARRAY
  items: STRING
  required: false
```

Put the field first to avoid quoting the entire YAML condition.

```yaml
when:
  all:
    - exists(facts.roles)
    - facts.roles contains "admin"
    - facts.roles not contains "suspended"
```

An omitted field skips both checks. An empty array is present and has no
matches. A numeric element fails request validation. For a string array,
`"administrator"` does not match the element `"admin"`. A string field such
as `facts.email contains "@example.org"` uses substring matching.

Use `facts.country in ["US", "CA"]` for a fixed set and
`facts.subject not in list.blocked_accounts` for a named List. Feature filters keep
the provider column first, as in `status in facts.statuses`.

When a Rule may skip a write, test the variable directly. For example,
`all: [vars.limit != null, vars.limit > 0]` skips the numeric check if the
limit is absent or null. A zero limit reaches the numeric check.
Use `exists(vars.limit)` if an explicit null counts as present.
See [null comparisons](../../spec/0.1/expression.md#null-comparisons).

For an external value, decide what a successful null result means. The
[payment example](../../examples/policies/fraud/pipelines/prepare-payment.yaml) tests
`feature.average_payment_1h == null` and omits the average when no value
is available. It returns the count even when the count is zero. The host
can then distinguish an absent average from a measured zero.

To explain a decision, follow the [engine trace](../../packages/codel-engine/README.md#trace-and-replay)
to the selected row. Keep customer-facing codes under `results.reasons`
with `visibility: PUBLIC`. A hit in a Rule never publishes a reason by itself.
If execution failed, start with the [diagnostic code](../../spec/0.1/errors.md).

## Express a threshold matrix

Use a [decision table](../../spec/0.1/table.md) when several thresholds use
the same inputs. Here both facts are required integers. Put specific cases
first. Check the boundary at 750 and incomes immediately below and above 20000.

```yaml
table:
  id: limits
  inputs: [facts.score, facts.income]
  outputs: [signal, vars.limit]
  rows:
    - [">= 750", ">= 20000", APPROVE, 500000]
    - [">= 650", ">= 10000", APPROVE, 100000]
  default:
    signal: REVIEW
    vars.limit: 0
```

Read each row from left to right in header order. If a review should
leave a previous limit unchanged, omit `vars.limit` from `default`. In a
conditional row, use `[">= 600", "*", REVIEW, {skip: true}]` to keep that
column in place. Writing `0` would replace the limit. See
[partial assignments](../../spec/0.1/table.md#output-cells-and-partial-assignments).

Call it with `- {id: price, table: limits, next: end}`. Check
`results.price.signal == "APPROVE"` in the Pipeline decision and return
`set: {limit: "${vars.limit}"}` on approval. If the data comes from two
independent GETs, use the [parallel example](../../tests/policies/parallel-table/registry.yaml)
and [its table](../../tests/policies/parallel-table/limits.yaml). Keep a
dependent request in a later step. Verify that skipped groups make no calls
and reversed completion order produces the same decision.

The first matching row wins. A Ruleset in `ALL` mode evaluates every Rule.
Keep scoring in the Ruleset. Test compound conditions explicitly and review a
[historical diff](../../packages/codel-cli/README.md#compare-historical-records-offline)
before deploying a change.

## Handle missing Feature values

When migrating a Feature, remove `fallback`. Decide what a successful
miss means in the Pipeline. For example, route `feature.score == null` to
`HOLD` before comparing the score with a threshold. A score of zero can
then follow the normal scoring rules. The same pattern handles an empty
Temporal history. A failed read stops execution before any business
decision. See [Lookup results](../../spec/0.1/feature.md#lookup-results).

For a calculated value, write `{id: total, expression: "facts.amount * 2"}`.
The compiler warns about older explicit EXPRESSION declarations. Keep
the formula, ID and metadata and remove `type` and `method`. Leave
`aggregate.method` and `temporal.method` in place.

Check the [aggregate return type](../../spec/0.1/feature.md#aggregate-result-types)
before passing a result to an Action or State. For example, the minimum
of integer amounts can populate an INTEGER parameter. Their average
requires NUMBER even when it equals a whole number.

## Share the source for related Features

Suppose a Rule checks recent declines and another uses all attempts for
the last hour. Start with a standalone Feature if only one count is needed.

Use singular declaration keys and plural import groups. For example,
`import.features` loads files containing `feature` and `feature_group`.
Each group has its own `feature` list. Cross-file State and typed return
contracts use `import.states` and `import.actions`. List, Model, Graph
and Service references need no import.

When migrating older policies, move a Feature's `feature_key` into `id`.
Preserve its separate display name and description. Keep any former opaque
system ID in upstream metadata. For Features without a `feature_key`
and Feature groups, move the former reference `name` into `id`. Existing
expressions and selectors keep using the same identifier. Confirm that
group IDs are unique across imports.

```yaml
feature:
  - id: declines_10m
    from: card_attempts
    name: "Declines in ten minutes"
    aggregate:
      method: COUNT
      where:
        all:
          - subject == facts.subject
          - status == "declined"
      window: 10m
```

Check `feature_sources.card_attempts.timestamp` in the Catalog to see
which column counts as [event time](../../spec/0.1/feature.md#event-time).
If the table has several time columns, the provider selects one in Bindings.

To add the second count, replace that declaration with a group. Move the
shared row selection into `source`. Keep
the decline filter on its member so successful attempts still count toward
the hourly total.

```yaml
feature_group:
  - id: card_velocity
    from: card_attempts

    source:
      where: subject == facts.subject

    feature:
      - id: declines_10m
        aggregate:
          method: COUNT
          where: status == "declined"
          window: 10m

      - id: attempts_1h
        aggregate:
          method: COUNT
          window: 1h
```

Keep `feature.declines_10m` in the existing Rule. Read the new counter as
`feature.attempts_1h`. If both declarations live in `history.yaml`, add
`import: {features: [history.yaml]}` to the caller. Define `facts.subject`
in the input contract and bind `card_postgres` in the host. With one decline
five minutes ago and one success twenty minutes ago, expect counts of
one and two. Check a different subject too.

Run `codel format --policy ./policy` on the complete policy. It formats the
Registry, imported resources and input schema. It leaves bindings alone.
It separates sections, resource declarations, steps and decision rows
with a blank line. It keeps each call and its parameters together.

In a Ruleset, put `mode` immediately after `name`, or after `id` when the
Ruleset has no name. This lets readers see how the Ruleset evaluates its Rules
before reading the list. See [payment risk](../../examples/policies/fraud/rulesets/payment-risk.yaml)
and [price offer](../../examples/policies/risk/rulesets/price-offer.yaml).
The formatter applies this order and expands `ruleset.rules` in evaluation
order, one ID per line. Use `codel fmt --policy ./policy --check` in CI to
check the same layout without writing files.

See [Feature groups](../../spec/0.1/feature.md#feature-groups) and the
[online payment example](../../examples/policies/fraud/features/payment.yaml)
for a shared filter and an expression that reads two group members.

## Advisory checks

Use `all` when every condition must hold and `any` when one match is enough.
Order the checks so a missing or invalid value stops evaluation before a
dependent read. The [eligibility Rule](../../examples/policies/agent-governance/rules/eligible.yaml)
checks scope and a positive amount before querying the vendor List.
The [purchase budget Pipeline](../../examples/policies/agent-governance/pipelines/purchase-budget.yaml)
checks the balance only after eligibility passes.

```yaml
when:
  all:
    - facts.scope_valid
    - facts.amount_cents > 0
    - facts.vendor in list.approved_vendors
```

Use a [`not` group](../../spec/0.1/expression.md#conditions) for logical
negation. In the [loyalty Rule](../../examples/policies/fraud/rules/loyalty-credit.yaml),
the first group checks that the provider flag is absent. The second excludes
customers with both velocity and device hits.

```yaml
when:
  all:
    - facts.evidence.loyal_customer
    - not:
        - exists(vars.provider_high)
    - not:
        - all:
            - exists(vars.velocity_hit)
            - exists(vars.device_hit)
```

Legacy guards with `&&`, `||` or unary `!` still compile. Both `codel compile`
and `codel lint` report `prefer_all`, `prefer_any` or `prefer_not`. Each
expression gets one warning with a suggested condition tree when possible.
Run `codel fmt` to migrate guards in evaluation order. Parentheses and
operator precedence determine the nesting. Run `codel fmt --check` to
verify formatting and recompile to review remaining warnings.
For example, in `!facts.active == facts.pending` the
negation applies to one operand. Wrapping the comparison in a new group
would change which expression is negated.

Write a positive condition directly. For example, the [payment velocity Rule](../../examples/policies/fraud/rules/payment-velocity.yaml)
checks `facts.type == "payment"`. If a policy wraps `facts.type != "payment"`
in a YAML `not` group, both `codel compile` and `codel lint` include a warning
like this one in `warnings`.

```json
{
  "code": "double_negation",
  "source": "rules/payment-velocity.yaml",
  "field": "/rule/payment_velocity/when/all/3",
  "message": "Remove the redundant negations from this condition.",
  "suggestion": "facts.type == \"payment\""
}
```

Locate the resource by kind and ID in `source`. List indices start at zero,
so `all/3` selects the fourth condition. Replace the entire selected condition,
including its outer `not`, with the suggested expression or group. Keep scalar
expressions as YAML strings. Recompile and test the affected decisions.

The compiler also recognizes nested `not` groups, `!!` and negated membership
tests. When two negations cancel, `double_negation` takes precedence over
the style warnings. Compilation leaves
the source and execution order unchanged. A successful `compile` omits
`warnings` when there are no findings.

Treat lint and coverage findings separately from compilation errors.
`codel lint` reports a provably shadowed row as `unreachable_row`.
For a scored `ALL` Ruleset, it estimates the possible total from the
sum of negative scores to the sum of positive scores, clipped to the
signed 32-bit range. It reports `impossible_score_range` when a simple
comparison with a numeric literal cannot hold for any integer in that
range. For example, a single 10-point Rule cannot reach `total_score >= 30`.
Test compound conditions explicitly because lint may leave them undecided.

`codel test --coverage` reports unobserved targets under `missed`.
It marks their reachability as `uncertain` in `missed_reachability`.
A missing test alone cannot establish that a row is unreachable.

## FAQ

**Which schema should I use?** Use `authoring.json` for `triage.yaml` and
`input.json` for `input-schema.yaml`. The [schema reference](../../spec/0.1/overall.md#schemas)
explains why `language.json` applies to individual normalized resources.

**Can I check a Rule on its own?** Select a language version in the SDK
or CLI for the isolated check, or use the latest supported version. Leave
the Rule unchanged. Check the complete policy through its Registry before
relying on the result.

**Can a valid document still be wrong?** Yes. A schema can accept a reference
to a missing Rule or a decision with a misplaced default. Follow the
[validation stages](../../spec/0.1/overall.md#from-sources-to-a-decision)
and [check each scenario](../examples.md#checking-a-scenario)
with a conforming implementation. The [package index](../../packages/README.md)
records current availability. Use the expected results above to trace each example by hand.

## Revision History

| Date | Changes |
|---|---|
| 2026-12-18 | Show direct Model and Graph calls and explain when State and Action declarations are needed. |
| 2026-12-18 | Choose State by ownership and commit timing. Read purchase funds from the ledger. |
| 2026-12-18 | Use Catalog operations and guard nullable responses. |
| 2026-12-18 | Distinguish Resource Bindings from the Resource Catalog used for authoring. |
| 2026-12-18 | Use Resource Catalog for the deployment contract available to policy authors. |
| 2026-12-18 | Separate decision values from Action arguments and delivery choices. |
| 2026-12-18 | Resolve logical IDs by catalog group and inspect inline signatures. |
| 2026-12-18 | Select Feature results from fields or a scalar value. |
| 2026-12-18 | Link the composite Redis lookup example. |
| 2026-12-18 | Document YAML punctuation diagnostics and formatting. |
| 2026-12-18 | Show matrix headers, partial assignments and the separate Table default. |
| 2026-12-18 | Use where for Feature selection and explain default columns. |
| 2026-12-18 | Show ordered `all` and `any` groups and explain migration warnings. |
| 2026-12-18 | Use structured negation and explain the `prefer_not` warning. |
| 2026-12-18 | Explain how to apply a double-negation suggestion to a condition. |
| 2026-12-18 | Document where to place `mode` in named and unnamed Rulesets. |
| 2026-12-18 | Match model signatures independently of deployment paths. |
| 2026-12-18 | Use business resource IDs in Feature and Service examples. |
| 2026-12-18 | Generate policies against required contracts. |
| 2026-12-17 | Check catalog field descriptions before selecting lookup columns. |
| 2026-12-17 | Identify lookup sources by catalog type and capability. |
| 2026-12-17 | Use an operator-supplied catalog to check external dependencies. |
| 2026-12-17 | Compare a login threshold change with a change to the history window. |
| 2026-12-17 | Select logical inputs with `from` and delivery destinations with `to`. |
| 2026-12-17 | Add built-in function selection and migration examples. |
| 2026-12-17 | Explain which input contract applies to each domain and standalone example. |
| 2026-12-17 | Align the examples with shared offline provider fixtures. |
| 2026-12-17 | Use typed Action declarations. |
| 2026-12-16 | Document singular declarations, plural references and provider list migration. |
| 2026-12-16 | Show how one Feature ID maps to Redis keys, Hash members and SQL columns. |
| 2026-12-16 | Add file splitting, resource selection examples, scanner migration and CLI checks. |
| 2026-12-16 | Explain how to choose among request data, external resources and action intents. |
| 2026-12-16 | Show how to move a standalone aggregate into a Feature group. |
| 2026-12-16 | Use direct null checks for optional request variables. |
| 2026-12-15 | Align the language references with Codel 0.1. |
| 2026-12-14 | Explain Registry language selection and standalone resource checks. |
| 2026-12-14 | Add scalar membership, nullable Feature results and decision explanations. |
| 2026-12-14 | Walk developers through a threshold change and a multi-file pricing edit. |
| 2026-12-14 | Add generation and editing steps with a pricing change and regression cases. |
