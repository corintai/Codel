# Codel Rule

A Rule tests one [condition](expression.md). A match may assign values,
contribute a score, do both or do neither.

## Fields

| Field | Contract |
|---|---|
| `id` | Required [resource ID](overall.md#document-and-resource-constraints). |
| `name` | Optional nonblank display name. |
| `when` | Required Boolean expression string or condition group. |
| `set` | Optional nonempty map of `vars.<name>` to scalar values. |
| `score` | Optional signed 32-bit integer. An explicit zero counts as a score. |
| `description` | Optional descriptive string. |

Signed 32-bit integers range from −2147483648 to 2147483647 inclusive.
Normalize integral scores such as `60.0` after range checking. Reject `80.5`.

Use a top-level `rule` object or [group of Rules](import.md#1-source-structure).
Reference its ID in `ruleset.rules` or a Pipeline step with `rule: <rule_id>`. See the
[Rule schema](schema/language.json#/definitions/rule). Omit `score` for
an unscored Rule. Omitting `set` leaves variables untouched.

## Conditions and input scope

Use [Rule scope](context.md#expression-scope) for `when` and `set`.
A miss evaluates no assignments and contributes no points. A completed miss and
a skipped call have different [results](pipeline.md#32-direct-call-results).

### Guarded Rule call

[External reads](context.md#external-reads) may use guarantees from a
caller's guard. Assume required strings `facts.author_id` and `facts.text`
and a required integer `facts.link_count`. The following Rule uses the
[authors Graph](graph.md#declaration) and [submission Model](model.md#declaration).

```yaml
rule:
  id: flagged_submission
  when:
    any:
      - service.scan.matched
      - graph.authors.count >= 2
      - model.submission.flagged
```

In the [text inspection example](service.md#text-inspection), change
`scan` to continue with `next: analyze`. The following steps call the
Rule after both reads complete and both coverage checks pass.

```yaml
- id: analyze
  parallel:
    - {id: authors, graph: author_network, start: facts.author_id, hops: 2}
    - id: submission
      model: submission_moderation
      params: {text: "${facts.text}", link_count: "${facts.link_count}"}
  next: inspect
- id: inspect
  rule: flagged_submission
  when:
    all:
      - results.scan.status == "COMPLETED"
      - service.scan.complete
      - results.analyze.status == "COMPLETED"
      - graph.authors.complete
  next: record_flag
```

The guard makes `graph.authors.count` available inside the Rule. The
`any` group stops at the first match. Reading a step output never repeats a call.

Append the [State steps](state.md#writes) `record_flag` and `clear_flags`
after `inspect`. Replace the original Pipeline decision with the
[counter decision](state.md#commit-and-retries). Both a completed call
and a skipped call continue to `record_flag`.

## Score and invocation results

| Invocation | Effect of a match |
|---|---|
| `ALL` Ruleset | Add the declared score once if present. Continue in Rule order. |
| `VETO` Ruleset | Stop this Ruleset with `DECLINE` regardless of the score. |
| Direct Pipeline step | Report `status: COMPLETED` and `matched: true`. A completed miss reports `matched: false`. |

A zero-point match still counts as a hit. Publish reasons only in the selected
[Pipeline row](pipeline.md#33-decision-rows-and-action-intents) under
`results.reasons`. Only a [scored Ruleset conclusion](ruleset.md#available-context)
can read `total_score`.

## Assigning request variables

```yaml
rule:
  id: adjust
  name: "Adjust amount"
  when: facts.amount > 100
  set:
    vars.limit: 6000
    vars.base: ${facts.amount}
    vars.manual_check: false
    vars.band: "high"
```

Each target must be `vars.` followed by a single identifier matching
`^[A-Za-z_][A-Za-z0-9_]*$`. Use a [scalar value](expression.md#value-expressions-and-interpolation).
`${facts.amount}` copies the value and `"amount-${facts.amount}"`
produces text. Write `"facts.amount"` to store the path itself.

For a scored match in `ALL`, check the proposed total for overflow first.
Evaluate assignments in ascending ASCII target order against the same
pre-write snapshot. Commit the assignments and score together on success. A failed expression aborts the request without partial writes.
Later calls observe committed [request variables](context.md#request-variables).
Assignments cannot change the current match or its configured score.

## Combining assignments and points

Assume a required integer `facts.batch_size` and an optional Boolean
`facts.expedited`. Only a large expedited batch writes the marker and
contributes points to a scored `ALL` Ruleset.

```yaml
rule:
  id: large_rush
  name: "Mark a large expedited batch"
  when:
    all:
      - facts.batch_size >= 100
      - exists(facts.expedited)
      - facts.expedited
  set: {vars.rush: true}
  score: 10
```

A miss leaves any previous `vars.rush` intact. To record both true and
false, use an unconditional Rule with `when: "true"` and assign the
Boolean expression via `${facts.batch_size >= 100}`. Keep conditional scoring in a
separate Rule in that case.

| Invalid edit | Reason |
|---|---|
| `set: {rush: true}` | The target must be `vars.rush`. |
| `score: ${facts.batch_size}` | Points are fixed integers. |
| Read a variable created only by a sibling assignment | All right-hand sides see the old snapshot. Split dependent writes into ordered Rules. |
| `when: results.large_batch.matched` | Rule scope has no caller results. Put this guard on a Pipeline step. |
