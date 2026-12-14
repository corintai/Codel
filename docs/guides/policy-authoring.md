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

Copy the two YAML blocks from the [minimal policy](../../spec/0.2/overall.md#minimal-policy)
into separate files. Save the policy as `triage.yaml` and its request
schema as `input-schema.yaml`. Keep `codel` next to `registry` in the policy.
It selects the language for the entire policy. The application supplies a request such
as `{"batch_size": 100}`. The policy reads it through `facts.batch_size`.

Follow that request through `triage.yaml`.

1. The Registry selects the `triage` Pipeline.
2. The Pipeline starts at the step named `check`, which calls the Rule
   `large_batch`. Its condition includes 100, so the Rule matches.
3. The Pipeline reads `results.large_batch.matched` and returns `review`.
   A smaller batch reaches the default row and returns `pass`.

Suppose batches of exactly 100 can now pass. Change just the Rule condition.

```diff
-  when: facts.batch_size >= 100
+  when: facts.batch_size > 100
```

Check three sizes by hand. A batch of 99 still passes, 100 now passes and
101 still goes to review. A request without `batch_size` fails input
validation before the Registry runs.

### 2. Follow the names across files

If you [split the policy](../../spec/0.2/import.md#moving-a-rule-to-a-new-file),
keep `codel` in `registry.yaml` and omit it from the Pipeline and Rule files.
The Pipeline also needs the path to the Rule file. The step, the Rule and
the file each have a different name. What changes if you rename one?

| Rename | Update | Preserve |
|---|---|---|
| Step `check` | Local `id` and every edge to it, including `entry` | `rule: large_batch` and `results.large_batch.matched` |
| Rule `large_batch` | Definition, step selectors, Ruleset lists and direct result reads | Local step IDs and filenames |
| File `rules/large-batch.yaml` after [splitting](../../spec/0.2/import.md#moving-a-rule-to-a-new-file) | Direct import paths from every caller | All IDs and result reads |

A Service step also controls its default `service.<step_id>` path.
Follow [explicit outputs](../../spec/0.2/service.md#service-invocation-in-a-pipeline)
before renaming references. Review string literals separately from expressions.

### 3. Add a pricing tier

Work in a copy of the [pricing example](../../examples/risk/risk-pricing/).
Start by [tracing a grade B quote](../getting-started.md). The base Rule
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
  name: Set the grade C base rate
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

## Working with optional data

Suppose a request can carry a list of roles. Add a field to the request
schema's `fields` map.

```yaml
roles:
  name: roles
  field_type: {array: {item_type: string}}
  required: false
```

Use `when: exists(facts.roles) && "admin" in facts.roles` in the Rule.
An omitted field skips the membership check. An empty array is present
and has no matches. A numeric element fails request validation.

For an external value, decide what a successful null result means. The
[payment example](../../examples/fraud/payment/online/prepare.yaml) tests
`feature.average_payment_1h == null` and omits the average when no value
is available. It returns the count even when the count is zero. The host
can then distinguish an absent average from a measured zero.

To explain a decision, follow the [engine trace](../../packages/codel-engine/README.md#trace-and-replay)
to the selected row. Keep customer-facing codes under `results.reasons`
with `visibility: public`. A hit in a Rule never publishes a reason by itself.
If execution failed, start with the [diagnostic code](../../spec/0.2/errors.md).

## FAQ

**Which schema should I use?** Use `authoring.json` for `triage.yaml` and
`input.json` for `input-schema.yaml`. The [schema reference](../../spec/0.2/overall.md#schemas)
explains why `language.json` applies to individual normalized resources.

**Can I check a Rule on its own?** Select a language version in the SDK
or CLI for the isolated check, or use the latest supported version. Leave
the Rule unchanged. Check the complete policy through its Registry before
relying on the result.

**Can a valid document still be wrong?** Yes. A schema can accept a reference
to a missing Rule or a decision with a misplaced default. Review the
[static checks](../../spec/0.2/overall.md#static-checks) and test behavior
with a conforming implementation. The [package index](../../packages/README.md)
records current availability. Until the engine is available, you can use
the expected results above to trace each example by hand.

## Revision History

| Date | Changes |
|---|---|
| 2026-12-14 | Explain Registry language selection and standalone resource checks. |
| 2026-12-14 | Add scalar membership, nullable Feature results and decision explanations. |
| 2026-12-14 | Walk developers through a threshold change and a multi-file pricing edit. |
| 2026-12-14 | Add generation and editing steps with a pricing change and regression cases. |
