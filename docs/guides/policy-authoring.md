# Write and modify Codel policies

[Tutorial](#steps) · [Resource choices](#choosing-a-resource) · [Worked patterns](policy-patterns.md) · [Advisory checks](#advisory-checks)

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

Use `step` for a Pipeline's steps and `route` for a router's branches.
Use `import.rules` to import files and `rules` to list Rule IDs. Keep
provider mappings in [Resource configuration](../runtime/resources.md#binding-contract).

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
Run `codel fmt` on the policy. Use `codel compile --resources FILE` and
`codel test --resources FILE` to check the selected resource definitions.
Playground replay packages load the frozen contracts automatically.

## Generate from a Resource Catalog

Give the agent the business rules, the input schema, the versioned
specification and read access to the intended deployment's `resources.yaml`.
Keep this file outside the policy's write permissions. Use environment
references for secrets. If an agent should see only public signatures,
supply an export or a host-filtered Catalog. Operators
maintain the [resource configuration](../architecture.md#resource-configuration) that
connects each logical ID to its provider.

With read access to the configuration, inspect the effective contracts and
compile offline. Anyone who can read the file can also see literal URLs,
paths and database names.

```sh
resources=examples/config/risk/resources.yaml
codel catalog list --offline --resources "$resources"
codel catalog describe --offline --resources "$resources" borrower_profiles
codel compile --offline -p examples/policies/risk --resources "$resources"
```

With only a public export, look up resource IDs and signatures directly in
the JSON. The `--resources` option requires a trusted configuration file,
so ask the host to run the compile check. A Rust host can also load the
export with `ResourceCatalog::from_json` and call `policy.check_catalog(&catalog)`
without opening providers.

Start with the [matching rules](../../spec/0.1/contracts.md). For each external read
or delivery, select the group for that declaration and read the entry
under its exact logical ID. Inspect `state_stores` for write access and
`destinations` for Action parameters. Check column
units, key types, operation parameters, Model inputs and output names
before writing expressions. Declare only parameterized return intents. Delivery intents take their signature from `destinations`.

For example, `borrower_profiles` in the [Risk Resource Catalog](../examples.md#domain-policies)
expects `where: subject == facts.subject` with a string `subject`. Read `credit_points` with an
explicit `field` when the local Feature has a different ID. Use
`loan_repayments` for a maximum over a history window. Treat `E_BINDING` as a failed check. Report the affected asset ID and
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
Use trusted resource configuration for real providers. Keep the same Registry, Pipeline
and input contract in both environments. A policy using only request
facts needs no mock providers.

The [payment policy](payment.md) uses a Feature,
a List and a Service to prepare a decision.
The [purchase budget policy](../../examples/policies/agent-governance/pipelines/purchase-budget.yaml)
reads the amount from `facts` and looks up the available balance by
`budget_id`. The host handles `SUBMIT_PURCHASE` and rechecks the
balance in the transaction that reserves funds.

### Choosing a history window

Ask whether the business rule resets at a boundary. Use `window: 7d` for
the last 168 hours and `window: {calendar: 1w}` for this week so far.
For monthly reporting, compare the [payment features](../../examples/policies/fraud/features/payment.yaml).
The three-month total includes this month. The previous-month total excludes it.
Keep the server time zone consistent across replicas.

When migrating, change `10m` to `10min` and remove `last_`. Replace
`{size: 1h}` with `1h` or `{size: 1, unit: HOUR}`. To preserve a historical
fixed 30-day month, change `3mo` to `90d`. Revalidate and record new
fixtures under the new policy version.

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
can supply 30 minutes of history. Define `failures_30m` with a `30min` window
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
Match components by name. For [Redis lookups](../runtime/connectors.md#redis-lookup-keys),
the order in `lookup.keys` determines the stored key even when predicates appear
in a different order.
Check types and units in the entry’s `fields` or `value`. Keep physical table
names, Redis prefixes and connections in `resources.yaml`.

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
fragment uses two entries in the [Risk resources](../../examples/config/risk/resources.yaml).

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

## Worked patterns

- [Choose values and built-ins](policy-patterns.md#choosing-a-value)
- [Handle optional data](policy-patterns.md#working-with-optional-data)
- [Express a threshold matrix](policy-patterns.md#express-a-threshold-matrix)
- [Handle missing Features](policy-patterns.md#handle-missing-feature-values)
- [Group related Features](policy-patterns.md#share-the-source-for-related-features)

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

Write a positive condition directly. For example, the [fraud Registry](../../examples/policies/fraud/registry.yaml)
checks `facts.type == "payment"`. If a policy wraps `facts.type != "payment"`
in a YAML `not` group, both `codel compile` and `codel lint` include a warning
like this one in `warnings`.

```json
{
  "code": "double_negation",
  "source": "registry.yaml",
  "field": "/registry/9/when/all/6",
  "message": "Remove the redundant negations from this condition.",
  "suggestion": "facts.type == \"payment\""
}
```

Locate the resource by kind and ID in `source`. List indices start at zero,
so `all/6` selects the seventh condition. Replace the entire selected condition,
including its outer `not`, with the suggested expression or group. Keep scalar
expressions as YAML strings. Recompile and test the affected decisions.

The compiler also recognizes nested `not` groups, `!!` and negated membership
tests. When two negations cancel, `double_negation` takes precedence over
the style warnings. Compilation leaves
the source and execution order unchanged. A successful `compile` omits
`warnings` when there are no findings.

`W_REDUNDANT_GUARD` marks a Pipeline or Rule condition already guaranteed by
every incoming path. For example, the [risk Registry](../../examples/policies/risk/registry.yaml)
checks monthly income before selecting `underwrite`. Repeating `facts.income > 0`
in the Pipeline would trigger this warning. The compiler compares parsed
predicates on immutable facts and checks individual conjuncts. It does not
infer arbitrary inequalities or rewrite a guard. Inspect `condition`, `source`,
`field` and `span` before editing. Verify other callers and preserve the
difference between an unmatched route and a skipped Pipeline.

For [nullable Features](../../spec/0.1/feature.md#guarding-nullable-values),
inspect the reported `causes` and the first unguarded use. In the
[inference policy](../../examples/policies/agent-governance/pipelines/inference.yaml),
a positive request count alone cannot justify spending tokens. The tier
step also checks `feature.used_tokens != null`, so missing usage follows
the existing HOLD path. Use an independently reviewed missing-value case
for each business decision. Never infer zero or an outcome from a warning.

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

**Can I check a Rule on its own?** Run `codel validate -p DIR --entry rule.yaml`
with the file relative to `DIR`. Leave the language declaration on the Registry. Check the complete policy through its Registry before
relying on the result.

**Can a valid document still be wrong?** Yes. A schema can accept a reference
to a missing Rule or a decision with a misplaced default. Follow the
[validation stages](../../spec/0.1/overall.md#from-sources-to-a-decision)
and [check each scenario](../examples.md#checking-a-scenario)
with a conforming implementation. Use the expected results above to trace each example by hand.

## Revision History

| Date | Changes |
|---|---|
| 2026-12-23 | Link to the Redis key format in the connector reference. |
| 2026-12-19 | Clarify single-file checks and link to the naming rules. |
| 2026-12-18 | Show direct Model and Graph calls and explain when State and Action declarations are needed. |
| 2026-12-18 | Choose State by ownership and commit timing. Read purchase funds from the ledger. |
| 2026-12-18 | Use Catalog operations and guard nullable responses. |
| 2026-12-18 | Distinguish resource configuration from the Resource Catalog used for authoring. |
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
