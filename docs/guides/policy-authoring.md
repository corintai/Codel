# Write and modify Codel policies

## Audience

Developers writing their first Codel policy or changing a decision in an
existing application. You can follow both examples with a text editor.

## Feature Overview

You'll change a batch-size threshold in a single file, then add a pricing
tier to a policy split across files. The first example shows how a Rule
affects a decision. The second shows why the order of Rules matters even
when every file is valid YAML.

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

Work in a copy of the [pricing example](../../examples/risk/risk-pricing/).
Start by [tracing a grade B quote](../getting-started.md). Keep the
[request contract](../../examples/risk/risk-pricing/input-schema.yaml),
[request](../../examples/risk/risk-pricing/request.json) and
[expected result](../../examples/risk/risk-pricing/expected.json) together. The base Rule
writes a rate to `vars.rate_bps`. A later Rule adds 100 basis points for
terms longer than 12 months.

Suppose grade C should receive a base rate of 700 basis points (7%) for
the same terms as grades A and B. At 24 months, the premium should bring
the quote to 800 basis points (8%).

Add `rules/grade-c-rate.yaml` under the scenario root. It inherits the
language version from the [pricing Registry](../../examples/risk/risk-pricing/registry.yaml).

```yaml
rule:
  id: grade_c_rate
  name: "Set the grade C base rate"
  when: facts.grade == "C" && facts.term_months in [6, 12, 24]
  set:
    vars.rate_bps: 700
```

In [price-offer.yaml](../../examples/risk/risk-pricing/rulesets/price-offer.yaml)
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
     - term_premium
```

Put the writer before the reader. The [premium Rule](../../examples/risk/risk-pricing/rules/term-premium.yaml)
depends on a base rate, so check `vars.rate_bps != null` if the base-rate
Rules can all miss. See [variable availability](../../spec/0.1/context.md#availability-at-a-read).

The first insertion establishes the direct import. The second controls
execution. Appending the ID after `term_premium` would yield 700 at
24 months because the premium would see no rate. Keep the existing
conclusion and Pipeline because they already handle any assigned rate.

## Inputs and Outputs

Try this request against the original and edited policies.

```json
{"operation": "credit.quote", "grade": "C", "term_months": 24}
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
from a reference. For example, a Service declares its operations, while a
Ruleset lists the IDs of existing Rules.

| Purpose | Current syntax | Migration |
|---|---|---|
| Declare operations in a Service | `service.operation` | Rename `operations` and keep each operation's `id`. |
| Declare Pipeline steps | `pipeline.step` | Rename `steps` and preserve step IDs and `next` targets. |
| Define branches in a router | `step.route` | Rename `routes` and keep the final default branch last. |
| Define decision table rows | `table.row` | Rename `rows` and preserve row order and column positions. |
| Declare providers in `bindings.yaml` | `provider` | Convert the `providers` map to a list and move each key into `id`. |
| Refer to a provider in a resource | `provider: inventory_api` | Keep the scalar ID. |
| Import files or reference IDs | `import.services`, `ruleset.rules`, `access.operations` | Keep the plural keys and the original items. |
| Supply data or return results | `params`, `fields`, `columns`, `conditions`, `results`, `reasons`, `actions` | Keep the existing names and value types. |

For [Service operations](../../spec/0.1/service.md#operation-fields),
move each former map key into the operation's `id`. Keep the Pipeline selector
`service: catalog.stock` and any provider permissions unchanged.

```yaml
service:
  - id: catalog
    provider: inventory_api

    operation:
      - id: stock
        name: Check stock
        method: GET
        path: /stock
        response:
          fields:
            available: BOOLEAN
```

Each operation ID is local to the Service. A second Service may also
declare `stock`. Use `name` and `description` for optional display text.

In `bindings.yaml`, declare the provider that `catalog` references. The host
resolves `INVENTORY_URL` when it opens the connection.

```yaml
provider:
  - id: inventory_api
    type: http
    url: "${INVENTORY_URL}"
    access:
      operations: [stock]
```

See [provider configuration](../architecture.md#provider-configuration). Keep
`operation: SET` and `operation: INCREMENT` as scalar values on State steps.
Run `codel fmt` after migrating both files, then compile and test the policy.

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
| A prediction from a specific revision | [Model](../../spec/0.1/model.md) | Estimate the probability of fraud. |
| A count of distinct entities reached through a relation | [Graph](../../spec/0.1/graph.md) | Count blocked accounts within two hops, after checking coverage. |
| An operation at a specific Pipeline step | [Service](../../spec/0.1/service.md) | Submit a document for inspection and read the response. |
| A value the policy maintains across requests | [State](#when-to-use-state) | Reserve part of a shared budget. |
| A follow-up action for the host | [`actions` in a decision row's `results`](../../spec/0.1/pipeline.md#33-decision-rows-and-action-intents) | Ask the host to submit the purchase after approval. |

The [payment policy](../../examples/fraud/payment/guide.md) uses a Feature,
a List and a Service to prepare a decision.
The [purchase budget policy](../../examples/agent-governance/purchase-budget/connected/registry.yaml)
reads the amount from `facts`. For an approved purchase it reserves funds
with State and returns `SUBMIT_PURCHASE` for the host to execute.

### Map a Feature to a stored value

Suppose a Rule reads `feature.payment_count_7d >= 5` and the request
supplies `facts.user_id` as the string `"10001"`. The three declarations below
are alternatives. Choose one for the storage layout you have. All three
keep the same Feature ID and Rule. See the [lookup key and field rules](../../spec/0.1/feature.md#lookup-keys-and-fields).

The comparison expects a numeric count. For both Redis examples, assume
counts are stored as JSON numbers and the [Redis provider](../../packages/codel-runtime/README.md#sql-and-redis)
uses `json: true`. The default Redis result is a string.

**Redis GET** reads one value per key. With the provider prefix `risk:`,
this reads `GET risk:user:10001:paid_7d`. The key template includes the
stored suffix `paid_7d` explicitly. Omit `field` because GET returns the
whole value.

```yaml
feature:
  - id: payment_count_7d
    provider: feature_redis
    lookup:
      method: GET
      key: "user:${facts.user_id}:paid_7d"
```

**Redis HGET** uses a Hash for each user. With the same prefix, this reads
`HGET risk:user:10001 payment_count_7d`. Omitting `field` selects the member
whose name matches `id`. If the Hash uses `paid_7d`, add `field: paid_7d`
beside `key`. Keep the provider prefix out of the template.

```yaml
feature:
  - id: payment_count_7d
    provider: feature_redis
    lookup:
      method: HGET
      key: "user:${facts.user_id}"
```

**RisingWave or PostgreSQL SELECT** uses `by` to find the user's row and
`field` to choose the result column. Here the request field `user_id`
matches the view column `customer_id`. The result comes from `paid_7d`.
Omitting `field` would select the column `payment_count_7d` instead.

```yaml
feature:
  - id: payment_count_7d
    provider: payment_metrics
    lookup:
      method: SELECT
      from: public.user_payment_metrics
      by:
        customer_id: "${facts.user_id}"
      field: paid_7d
```

**Before renaming a Feature**, check whether HGET or SELECT relies on the
default. To keep the existing storage mapping, set `field` to the old ID
before changing `id` and updating references. For an externally managed
feature store, spelling out `field` makes the storage contract visible.
For GET, preserve the key template.

### When to use State

Use State when a decision needs to maintain a business value across
requests, such as a running count of consecutive failures.

| Choice | What it holds | Lifetime and updates |
|---|---|---|
| [`vars`](../../spec/0.1/context.md#request-variables) | An intermediate value | Rules, Tables and Service steps can write it during one request. |
| [Feature](../../spec/0.1/feature.md) | A value calculated or looked up by the policy | The first read determines the value for this request. Use a [temporal Feature](../../spec/0.1/feature.md#temporal) for elapsed time. |
| [State](../../spec/0.1/state.md) | A record shared by requests using the same key in the same scope | State steps stage writes. A successful commit makes them visible to subsequent requests. |
| Cache | A copy of a previous result | The host can reuse it within the resource's freshness rules. Policies cannot write cache entries directly. |

Suppose a user fails twice, signs in successfully, then fails again, all
within ten minutes. Once the history includes all four attempts, the
[ten-minute Feature](../../examples/fraud/account-takeover/connected/registry.yaml)
counts **three** failures. A State counter that increments on failure and
resets to zero on success holds **one**.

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

The [knowledge ingestion policy](../../examples/agent-governance/knowledge-ingestion/registry.yaml)
uses a [Service](../../examples/agent-governance/knowledge-ingestion/services/document.yaml)
to scan text, a Graph to check related accounts and a Model to classify
the submission. It updates State only after both coverage checks succeed.

When migrating a policy that used `content` and `import.contents`, declare
the scanner as a Service and import its file with `import.services`. Place
access checks before the [scan step](../../examples/agent-governance/knowledge-ingestion/pipelines/ingest.yaml).
Check `complete` before acting on `matched`. The [typed response example](../../spec/0.1/service.md#text-inspection)
shows how to send incomplete scans to review. See [provider configuration](../architecture.md#provider-configuration)
for the corresponding host changes.

When changing a [Model revision](../../spec/0.1/model.md#input-dependencies),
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

The [payment example](../../examples/fraud/payment/online/prepare.yaml)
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
For a [branch](../../examples/fraud/payment/pipelines/payment.yaml),
put `next` on each route and finish with `- {default: true, next: risk_check}`.
Use distinct step IDs when calling the same resource twice. Each call has
its own `results.<step_id>` entry if reached.

For a [decision without steps](../../examples/fraud/payment/pipelines/unhandled.yaml)
omit `step`. Use a final default even for a single outcome.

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
`facts.subject not in list.denied` for a named List. Feature filters keep
the provider column first, as in `status in facts.statuses`.

When a Rule may skip a write, test the variable directly. For example,
`vars.limit != null && vars.limit > 0` skips the numeric check if the
limit is absent or null. A zero limit reaches the numeric check.
Use `exists(vars.limit)` if an explicit null counts as present.
See [null comparisons](../../spec/0.1/expression.md#null-comparisons).

For an external value, decide what a successful null result means. The
[payment example](../../examples/fraud/payment/online/prepare.yaml) tests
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
  columns: [facts.score, facts.income]
  row:
    - conditions: [">= 750", ">= 20000"]
      signal: APPROVE
      set: {vars.limit: 500000}
    - conditions: [">= 650", ">= 10000"]
      signal: APPROVE
      set: {vars.limit: 100000}
    - default: true
      signal: REVIEW
      set: {vars.limit: 0}
```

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

## Share the source for related Features

Suppose a Rule checks recent declines and another uses all attempts for
the last hour. Start with a standalone Feature if only one count is needed.

Use singular declaration keys and plural import groups. For example,
`import.features` loads files containing `feature` and `feature_group`.
Each group has its own `feature` list. The other external declarations
`list`, `model`, `service`, `graph` and `state` also take a list, even for
one item.

When migrating older policies, move a Feature's `feature_key` into `id`.
Preserve its separate display name and description. Keep any former opaque
system ID in upstream metadata. For Features without a `feature_key`, Services
and Feature groups, move the former reference `name` into `id`. Existing
expressions and selectors keep using the same identifier. Confirm that
group IDs are unique across imports.

```yaml
feature:
  - id: declines_10m
    name: "Declines in ten minutes"
    provider: card_pg
    aggregate:
      method: COUNT
      from: card_attempts
      by:
        subject: ${facts.subject}
      where: status == "declined"
      window:
        size: 10m
        on: occurred_at
```

To add the second count, replace that declaration with a group. Move the
provider to the group and the shared row selection into `source`. Keep
the decline filter on its member so successful attempts still count toward
the hourly total.

```yaml
feature_group:
  - id: card_velocity
    provider: card_pg

    source:
      from: card_attempts
      by:
        subject: "${facts.subject}"
      timestamp: occurred_at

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
in the input contract and bind `card_pg` in the host. With one decline
five minutes ago and one success twenty minutes ago, expect counts of
one and two. Check a different subject too.

Run `codel format --policy ./policy` on the complete policy. It formats the
Registry, imported resources, input schema and optional `bindings.yaml` at the
policy root. It separates sections, resource declarations, steps, decision rows
and provider definitions with a blank line. It keeps fields together within
a Model, Graph or Service operation and separates adjacent declarations with one
blank line. It expands `ruleset.rules` in evaluation order, one ID per line.
Use
`codel fmt --policy ./policy --check` in CI to check the same layout without
writing files.

See [Feature groups](../../spec/0.1/feature.md#feature-groups) and the
[online payment example](../../examples/fraud/payment/online/features.yaml)
for a shared filter and an expression that reads two group members.

## Advisory checks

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
and [check each scenario](../../examples/README.md#checking-a-scenario)
with a conforming implementation. The [package index](../../packages/README.md)
records current availability. Until the engine is available, you can use
the expected results above to trace each example by hand.

## Revision History

| Date | Changes |
|---|---|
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
