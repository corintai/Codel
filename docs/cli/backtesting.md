# Backtest and compare policies

Use `backtest` for a complete offline run or [`diff --records`](#compare-historical-records-offline) for a sampled report. Both commands accept historical Records. Use `backtest` for [independent Events](#backtest-independent-events) or [ordered State simulation](#backtest-continuous-events).

## Save a baseline before editing a policy

Run one policy on a batch of [Events](#backtest-independent-events) with
`--save-baseline`. After editing the same policy directory, pass the saved
directory to `--baseline-run`. The second run uses the archived samples
and verifies the original results before publishing a comparison. Use
[Records](#backtest-independent-records) instead when you already have
recordings from earlier executions.

Try this from the workspace root with a freshly built CLI. It edits only
a temporary copy of the pricing policy.

```sh
work=$(mktemp -d)
cp -R examples/policies/risk "$work/policy"
cat > "$work/events.jsonl" <<'JSONL'
{"schema_version":1,"kind":"event","id":"q24","as_of":1767225600,"facts":{"operation":"credit.rate","grade":"B","term_months":24},"observations":[]}
{"schema_version":1,"kind":"event","id":"q12","as_of":1767225601,"facts":{"operation":"credit.rate","grade":"B","term_months":12},"observations":[]}
JSONL
target/debug/codel backtest --policy "$work/policy" --dataset "$work/events.jsonl" \
  --save-baseline --output "$work/original"

rule="$work/policy/rules/term-premium.yaml"
sed 's/+ 100/+ 125/' "$rule" > "$work/edited.yaml"
mv "$work/edited.yaml" "$rule"
target/debug/codel backtest --policy "$work/policy" --baseline-run "$work/original" \
  --output "$work/comparison"
cat "$work/comparison/summary.json"
cat "$work/comparison/decisions.jsonl"
```

Both decisions stay `APPROVE`. Only `q24` changes, from 650 to 675 basis
points in `set.rate_bps`. Expect `denominator=2`, `changed=1`,
`outcome_changed=0` and `output_fields_changed={"rate_bps":1}`.
A zero denominator means there is no usable comparison.

Keep the entire saved directory private. Its extra `inputs/` directory
contains the exact dataset, policy sources, input schema, any offline
Catalog and any supplied initial State. These may include personal data.
Share only the comparison reports with authorized consumers. They can
also contain sensitive decisions.

Use `--save-baseline` on a single-policy Event run, including
[continuous simulations](#backtest-continuous-events). The comparison
inherits the original dataset, mode, field projection and initial State.
Omit `--dataset`, `--baseline`, `--mode`, `--project-facts` and
`--initial-state` with `--baseline-run`. The candidate inherits the saved
registry and input schema paths relative to the new `--policy` directory
and uses the saved Catalog. Override any of these independently with
`--entry`, `--input` or `--catalog`. The baseline always uses its archived files.
If a report file fails its checksum, validation stops with `E_DATASET`
before either policy runs. If the recomputed baseline differs from a saved
decision, `E_REPLAY` identifies the first mismatched line.
Supply `--allow-mock` on both commands if the data contains mocks.
New calls without frozen evidence remain `missing`. Reuse the baseline for
more edits by choosing a fresh output directory each time.

## Query a SQLite result

Add `--output-format sqlite` to any backtest. Keep passing a fresh **directory**
to `--output`. The CLI writes `manifest.json` and `results.sqlite` there.
Only `--save-baseline` adds the private `inputs/` archive. The CLI includes
SQLite. You can use any compatible SQLite reader with JSON support to
inspect the database after checking the manifest and file hash.

To try it, run the pricing example above, then compare again using the
same saved baseline. The second command uses the optional SQLite shell.

```sh
target/debug/codel backtest --policy "$work/policy" --baseline-run "$work/original" \
  --output-format sqlite --output "$work/queries"
sqlite3 -readonly "$work/queries/results.sqlite" <<'SQL'
SELECT id, baseline_outcome, candidate_outcome,
       json_extract(baseline_json, '$.decision.set.rate_bps') AS old_rate,
       json_extract(candidate_json, '$.decision.set.rate_bps') AS new_rate
FROM decisions WHERE changed = 1 ORDER BY sample_index LIMIT 50;
SELECT summary_json FROM run_reports;
SQL
```

Expect one changed row, `q24`, with rates 650 and 675. Filter on
`outcome_changed = 1` for changes to the outcome alone. New SQLite reports
index both filters independently. Use `samples` for lists,
`decisions` for detail and `errors` for diagnostics. Use
`sample_index > last_seen_index` and order by `sample_index` to page through
large runs. Ineligible pairs have NULL change flags.

The default remains `--output-format jsonl`. Either output format can
[save or replay a baseline](#save-a-baseline-before-editing-a-policy).
The CLI detects the saved format from its manifest. Replaying a SQLite
baseline without specifying an output format produces JSONL.
See the [SQLite layout and checksums](../domains/backtesting/design.md#sqlite-results).

## Backtest independent Records

Use `backtest` for a complete per-request comparison. Point `--baseline`
at the original policy and `--policy` at the candidate. Each JSONL line
requires `schema_version: 1`, `kind: "record"`, a unique nonblank string
`id` and the complete original Codel `record`. Preserve numeric types.
Split datasets by original policy revision and recorded Catalog revision.
Use `--catalog FILE` for both policies or supply `--baseline-catalog FILE`
to replay the original snapshot against a different candidate Catalog.
If the resolved calls change, the candidate needs matching observations
even when both policies have identical source. Changing a Feature
source's timestamp or projected input type requires evidence for the
new query. A description-only change can reuse the original observation.
Keep [query metadata](../sdk/rust.md) intact when exporting Events and
supplements, including failed queries. When the two Catalogs disagree
on List matching, Model outputs or State value type, include the resolved
declaration for each observation. Ambiguous source declarations fail
validation with `E_DATASET`.

Run this example from a checkout with a freshly built CLI. It uses one
fixture and compares the policy with itself. Expect one unchanged decision.

```sh
p=examples/policies/fraud
data="$PWD/examples/test/fraud/transfer-verification"
work=$(mktemp -d)
target/debug/codel explain -p "$p" -f "$data/request.json" --fixture "$data/fixtures.json" \
  --fixture-case "manual review" --record "$work/record.json" >/dev/null
python3 - "$work/record.json" > "$work/records.jsonl" <<'PY'
import json, sys
with open(sys.argv[1]) as saved:
    print(json.dumps(dict(schema_version=1, kind="record", id="tx-1", record=json.load(saved))))
PY
target/debug/codel backtest --policy "$p" --baseline "$p" \
  --dataset "$work/records.jsonl" --mode independent \
  --output "$work/results" --progress jsonl
cat "$work/results/summary.json"
```

For a well-formed request object, `explain --record` also saves a
replayable rejection when input validation fails, including decimal
overflow and underflow that violates the input type. The command still
returns `E_INPUT_SCHEMA`. With `--fixture-case`, a replacement supersedes
the entire original field before validation. Malformed JSON and duplicate
keys fail before recording, including in replaced fields. A top-level
array, scalar or null fails before recording with or without fixtures.

Use a new output directory under an existing parent. The command validates
and spools the dataset privately, verifies each baseline by strict replay,
then compares the candidate on that request's frozen inputs. It never
loads bindings, dispatches Actions or writes production State. A missing
call or ambiguous reply excludes the pair even if the policy handles a Service failure.
A verified baseline rejection counts as a row error, including a numeric
`E_INPUT_SCHEMA` with no observations. Continue with later rows. Reject an
inconsistent tape even if it claims an input error. The same distinction
applies to `diff --records`. Replay alone cannot prove that a Record came
from production.

On exit 0, read the manifest path from stdout. For the default format, verify the five file hashes
in `manifest.json` and check `summary.json` for exclusions before using
`decisions.jsonl`, `errors.jsonl`, `transitions.json` and `coverage.json`.
Protect the files as sensitive data. Optional progress and failure events
go to stderr. Exit 1 reports a run failure, 2 invalid arguments and 130
cancellation. Failures before publication leave the destination untouched.
See the [result contract](../domains/backtesting/design.md#result-files).

### Compare Action destinations

Both commands compare the ordered logical destinations of emitted Actions.
For example, removing `to: notify` while returning the same Action and
parameters leaves `changed` at zero for a single comparable request.

| Report | Where the routing change appears |
|---|---|
| `backtest` | `diff.destinations_changed` is true in `decisions.jsonl`. The `destinations_changed` count in `summary.json` is 1. |
| `diff --records` | `effects.fields.destinations` is 1. The field is absent at zero. The first 100 requests with effect changes appear in `effects.samples` with their indices and changed fields. |

Each comparable request counts once for destinations even if several
Actions move. A single-policy backtest has no comparison and reports a
null destination count. Neither report verifies physical delivery.
Add `--check-effects` to `diff --records` to reject routing changes.

### Supplement candidate reads

If a new branch needs data absent from a Record, prepare a separate
[version 1 supplement](../domains/backtesting/design.md#p2-a-supplemented-records)
with the [SDK adapter](../sdk/rust.md#supplemented-records).
Freeze the evidence first, then run the comparison offline.

```sh
codel backtest --baseline ./original --policy ./candidate \
  --dataset ./records.jsonl --supplement ./supplement.jsonl \
  --workers 4 --output ./results --progress jsonl
```

Match rows by exact request ID. A sparse file may omit IDs and use any
row order. Keep observations within a row in call order. The original
Record has priority, including observed failures. Only the candidate can
consume extra read-only replies. A missing read excludes a pair only if
execution reaches it. Never patch request facts, State or commits.

Use `--workers` from 1 to 64 (default 1). Output follows Record order.
Mocks require `--allow-mock`. Any supplied mock marks the entire run
`synthetic_mixed`, even when unused. Inspect `summary.json` under
`supplement_usage` for actual usage and `candidate.evidence_used` in
`decisions.jsonl` for the ordered sources of each candidate decision.

## Backtest independent Events

Use an Event when you have the original request or a reconstruction of
it. Supply one JSON object per line with a unique ID, Unix time in seconds,
facts and frozen observations. Run this example from the workspace root
with a fresh output path.

```sh
work=$(mktemp -d)
printf '%s\n' '{"schema_version":1,"kind":"event","id":"q24","as_of":1767225600,"facts":{"operation":"credit.rate","grade":"B","term_months":24},"observations":[]}' > "$work/events.jsonl"
target/debug/codel backtest --policy examples/policies/risk \
  --dataset "$work/events.jsonl" --workers 4 --output "$work/results" --progress jsonl
```

Add `--baseline DIR` to simulate both policies on each request. Omit it
for candidate decisions and coverage alone. Each side starts fresh at
the row time. The default input check is strict. Use `--project-facts` to
select each policy's declared fields recursively before validation.
An overflow in a discarded nested field leaves its siblings intact. Missing required
fields still cause a per-side error. A number outside one policy's input
contract also fails only that side of the Event. This includes overflows
such as `1e400`. Malformed JSON, duplicate keys and invalid envelope fields
still invalidate the dataset. For Record comparisons
the original must pass baseline verification. A stricter candidate can
reject a number without interrupting the remaining comparisons. The
[request number rules](../../spec/0.1/context.md) apply to the digits in
the dataset. Keep [original numeric fields](../sdk/rust.md#replay) on
both accepted and rejected Records, including inherited fixture fields. Previously rounded values in older Records
cannot recover lost precision.

Prepare [frozen observations](../sdk/rust.md#independent-events)
for external calls, State reads and commits. A reached gap gives `missing`.
The runner never calls live providers or carries writes to another row.
Mocks require `--allow-mock`. Inspect each side's `input_fields` and
`evidence_used` in [the results](../domains/backtesting/design.md#p2-b-event-results).

## Backtest continuous Events

Use continuous mode to test how committed writes change later decisions.
Supply Events in nondecreasing `as_of` order. Ties follow file order. Include
frozen observations for external calls and omit all State reads and commits.
The following run approves the first two requests and reviews the third.

```sh
work=$(mktemp -d)
for id in 1 2 3; do
  printf '%s\n' "{\"schema_version\":1,\"kind\":\"event\",\"id\":\"$id\",\"as_of\":1000,\"facts\":{\"operation\":\"case.review\",\"case_id\":\"A\",\"assigned\":true,\"severity\":\"normal\",\"age_hours\":1},\"observations\":[]}"
done > "$work/events.jsonl"
target/debug/codel backtest --policy tests/policies/case-review \
  --dataset "$work/events.jsonl" --mode continuous --initial-state empty \
  --output "$work/results"
cat "$work/results/decisions.jsonl"
```

Use one worker. Add `--baseline DIR` to run two isolated histories. Replace
`empty` with a [complete snapshot](../domains/backtesting/roadmap.md#continuous-simulation)
to start with known values. Supply a frozen `--catalog FILE` when the policy
omits State value types. It applies to both policies unless overridden by
`--baseline-catalog FILE`. The manifest records the Catalog revision, initial
state choice or snapshot hash, and the assumed file order. Both manifest
and summary mark `history=assumed_scenario`. Check `denominator` and
`excluded` in the summary before interpreting results. A paired denominator
counts only rows where both sides returned decisions.

Inspect each side's `state.reads`, `staged` and `commit` and the pair's
`diff.writes_changed`. Missing or ambiguous evidence blocks later requests
on that side. See `blocked_by` for the first gap. To reproduce a row, replay
the prefix from the same initial state. A simulation alone cannot establish
production write order.

## Compare historical records offline

```sh
codel diff --policy ./baseline --against ./candidate --records ./history --report ./impact.json
codel explain --policy ./baseline --facts request.json --as-of 1767225600 --fixture ./observations.json
```

Use a single Record, a nonempty JSON array or a directory of JSON files
in filename order. Each baseline must pass strict replay. The candidate
uses the original facts, time and limits. Each requested observation must
match an unused recorded call in order, including its declaration and
parameters. Unneeded observations may be skipped. A new or changed call
is incomparable, even if it could otherwise fall back. Commits are matched
as data. Neither operation contacts providers or persists State.

Add `--strict-evidence` to `diff --records` to reject ambiguous matches
using the [backtest rules](../domains/backtesting/design.md#repeated-calls).
An identical verified policy can reuse the positional replay result. With
a changed policy, conflicting replies for indistinguishable calls can make
a row incomparable. By default the candidate takes the first matching
reply. The same flag works with observation arrays passed to
`execute --fixture` and `explain --fixture`. Named fixture cases use their
own call expectations.

For a Record with `catalog_revision`, supply the original snapshot with
`--catalog FILE` to `replay` and `diff --records`. Group records by revision.
Missing or mismatched snapshots prevent replay. Older records without
this field still require exact call and result matches. Supply the original
snapshot if it was used to resolve those declarations.

Inspect `comparable`, `incomparable`, `missing` and `errors` before interpreting
transitions. Only successful pairs contribute to distributions. The report
includes reason and action counts, changed response fields and up to 100
changed indices. A successful command can include incomparable rows. An
invalid baseline stops the command. Protect reports like internal records.
Use a new report path outside the history directory. The CLI refuses overwrites.

For `execute` and `explain`, `--fixture` also accepts the JSON `observations` array
from a trusted record. Supply its exact `--as-of` time. Paths for fixtures,
records and reports are relative to the working directory. To detect shadowed
numeric thresholds, use `lint`. It compares simple bounds on the same field
and preserves strict versus inclusive endpoints.

### Decision response

Run `codel execute --response` for a public decision, or
`codel explain --response` to include its execution tree. Each command
evaluates once and can call providers and commit State. For example, a
policy that selects manual review can return

```json
{"execution_id":"ex_Nuf7B5_0TBe7qYcOpM","decision":{"outcome":"REVIEW"}}
```

- `execution_id` identifies one execution. A new evaluation generates a
  new case-sensitive ID even for identical facts. A host replaying a
  cached response preserves the original ID. The ID is independent of
  policy time, the host's request ID and any Action delivery IDs.
- `decision` contains the policy output with only `PUBLIC` reasons.
  Plain `execute` and replay still return the original policy result.
- `trace` contains `pipeline`, `summary.rules`, `revision`, `as_of` and
  `truncated`. Optional `features`, `services`, `models` and `actions`
  describe the values and calls used by that run. Service and model calls
  include `duration_us` when measured. An action indicates intent.
  The host tracks delivery separately.

In Rust, call `Policy::execute_response` for a public decision. For a
trace, allocate `let execution = codel::Execution::new()?` before calling
`Policy::record_detailed`. Pass that execution and the resulting pair to
`policy.decision_response(execution, &record, details)`. A host that
already records without tracing can use `execution.response(&decision)`.
Keep the full recording private. Hosts can add a request ID, HTTP status,
timing and provider diagnostics. Restrict traces to trusted callers
because operands and feature values can expose inputs.

Use `--response --profile` for local debugging. It also includes a private
`record` containing the full result, inputs, observations, events and
profile. Keep this field out of client responses. With either output
format, `--record FILE` saves the replay data separately. Add
`--failure-profile FILE` to save a private partial trace on runtime failure.
The command still exits with an error. An input rejected before evaluation
may have no trace.

For an observation array, use `explain --offline --profile --fixture FILE`
with the original Catalog and `--as-of` time. A missing call makes the
comparison inconclusive. This mode never fetches data or commits State.

To inspect outbound payloads, add `--plan-actions` to a live
`explain --response --profile --bindings FILE` invocation. The private
envelope contains the execution ID and projected parameters. The CLI does
not allocate a request ID. A trusted host can supply its own `request_id`
before first delivery.
Check for `plan_error` before delivery. A decision can already have committed
State even if projection failed.

`codel deliver-record --policy POLICY --bindings FILE --record PRIVATE_JSON --journal JOURNAL`
**sends real actions**. Supply only a trusted, committed envelope generated
by your host. A revision check cannot authenticate a record. Keep the
same envelope and journal for retries to preserve the original delivery
IDs. Never supply a downloaded project or client-submitted record.

For strict offline regression checks, use `exact_decision` in a verify
assertion to compare the full internal result, including ordered actions,
parameters, reasons and output fields. Optional `rule_events` checks the
ordered rule, score and veto events. The optional `resource_calls` array checks
each recorded call in order, including the binding and full argument values.
Changing a lookup key now fails a strict Playground assertion even if the
fixture would return the same reply. An empty array asserts no events or
calls of the corresponding type.

### Model verification and candidate checks

```sh
codel explain --policy baseline --bindings bindings.json --profile --record decision.json
codel replay --policy baseline --record decision.json
codel reverify --policy baseline --record decision.json --bindings bindings.json --atol 0.000001
codel diff --policy baseline --against candidate --records history --target-bindings next.json --gate --report comparison.json
```

Use `--profile` only where sensitive operand values can be shown. The CLI
prints the registry and selected pipeline trees, condition details, timing
and metrics separately from the saved record. Each attempted row's top-level
condition carries its zero-based `row` index. The parent’s `row` identifies
the selected row, including a default with no condition. A node’s `events`
array indexes `trace`, while `skips` indexes `profile.events` for skipped
checks at that node. If `profile.truncated` is true, use the
event list for the complete path.
Replay stays offline. Reverification requires the evidence from a runtime
record and makes live predictions using recorded inputs. Both `--atol` and
`--rtol` default to zero.

For a historical diff, optionally add a top-level feedback object to each
journal record. Keep the original record in the trusted journal.

```json
{"feedback":{"request_id":"purchase-17","expected_outcome":"REVIEW"}}
```

Use the original request ID from the journal. Each supplied ID must be unique across the run. The report separates
unlabelled and incomparable records from directly comparable feedback.
The compatibility section flags changes to the input schema and required
resources for review. Use `--target-bindings` for actual candidate binding
validation, including any HTTP activation cases. The comparison itself uses
recorded observations. With `--gate`, errors, incomparable cases and changes
from a correct to an incorrect labelled decision cause a nonzero exit. An
unlabelled decision change alone does not fail the gate.

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-28 | Save an Event baseline, compare edits and query SQLite reports. |
| 2026-12-26 | Describe public decision responses, execution IDs and the detailed execution tree. |
| 2026-12-22 | Explain destination changes in both comparison reports. |
| 2026-12-22 | Document optional strict evidence matching. |
| 2026-12-19 | Separate supported commands from historical proposals. |
