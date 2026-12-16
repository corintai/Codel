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

If you [split the policy](../../spec/0.1/import.md#moving-a-rule-to-a-new-file),
keep `codel` in `registry.yaml` and omit it from the Pipeline and Rule files.
The Pipeline also needs the path to the Rule file. The step, the Rule and
the file each have a different name. What changes if you rename one?

| Rename | Update | Preserve |
|---|---|---|
| Step `check` | Local `id`, incoming edges and `results.check.matched` | `rule: large_batch` |
| Rule `large_batch` | Definition, step selectors and Ruleset lists | Local step IDs, result reads and filenames |
| File `rules/large-batch.yaml` after [splitting](../../spec/0.1/import.md#moving-a-rule-to-a-new-file) | Direct import paths from every caller | All IDs and result reads |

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

## Choosing a value

Use double quotes for text such as `name: "Review a batch"` and
`vars.label: "hello"`. Keep IDs, references and enums such as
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

Write a [step](../../spec/0.1/pipeline.md#2-supported-steps) directly in
`steps`. For example, `- {id: check, rule: large_batch, next: end}` calls the
Rule and then evaluates the Pipeline decision. Add a display `name` if it
helps explain the call. Keep the reserved target `end` lowercase.

The compiler starts at the only step with no incoming edges. Follow
`next` to trace the flow, even if steps appear in a different file order.
For a [branch](../../examples/fraud/payment/pipelines/payment.yaml),
put `next` on each route and finish with `- {default: true, next: risk_check}`.
Use distinct step IDs when calling the same resource twice. Each call has
its own `results.<step_id>` entry if reached.

For a [decision without steps](../../examples/fraud/payment/pipelines/unhandled.yaml)
omit `steps`. Use a final default even for a single outcome.

## Working with optional data

Suppose a request can carry a list of roles. Add a field to the request
schema's `fields` map.

```yaml
roles:
  type: ARRAY
  items: STRING
  required: false
```

Use `when: exists(facts.roles) && "admin" in facts.roles` in the Rule.
An omitted field skips the membership check. An empty array is present
and has no matches. A numeric element fails request validation.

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
  rows:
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
Keep scoring in the Ruleset. Use `lint` to find repeated rows and simple
shadowed bounds. Test compound conditions explicitly and review a
[historical diff](../../packages/codel-cli/README.md#compare-historical-records-offline)
before deploying a change.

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
| 2026-12-16 | Use direct null checks for optional request variables. |
| 2026-12-15 | Align the language references with Codel 0.1. |
| 2026-12-14 | Explain Registry language selection and standalone resource checks. |
| 2026-12-14 | Add scalar membership, nullable Feature results and decision explanations. |
| 2026-12-14 | Walk developers through a threshold change and a multi-file pricing edit. |
| 2026-12-14 | Add generation and editing steps with a pricing change and regression cases. |
