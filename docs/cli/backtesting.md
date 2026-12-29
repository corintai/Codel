# Backtest and compare policies

Use `backtest` for a complete offline run or [`diff --records`](#compare-historical-records-offline) for a sampled report. Both commands accept historical Records. Use `backtest` for [independent Events](#backtest-independent-events) or [ordered State simulation](#backtest-continuous-events).

`backtest` writes a [SQLite report](#query-a-sqlite-result) by default.
Use `--output-format jsonl` for separate JSON and JSONL files.
Use a [wide CSV](#backtest-a-wide-csv) for scenarios or JSONL for Events and
Records. `--progress jsonl` reports evaluation progress on stderr at the
start, every 1,024 completed rows and at the end.

## Backtest a policy change

[简体中文](backtesting-zh.md)

Which loans would need review if the minimum credit score rose from 700 to
720? Run `codel backtest` twice from the repository root in the same shell.
The [sample CSV](../../examples/test/risk/underwrite/samples.csv) contains three
applications. Each row has a unique `id`, an `as_of` time in Unix seconds,
request fields and two resource responses (`feature.credit_points` and
`feature.max_days_late`). Codel reads them offline, so this example needs
no external services or `--resources`.

**1. Save the baseline.** Codel archives the original policy, samples and
results together. Keep this directory private when using real data.

```sh
work=$(mktemp -d)
codel backtest -p examples/policies/risk \
  --dataset examples/test/risk/underwrite/samples.csv \
  --save-baseline --output "$work/baseline"
```

**2. Change the threshold and compare.** Edit a temporary copy of the
[underwriting rule](../../examples/policies/risk/pipelines/underwrite.yaml).
`--baseline-run` reuses the archived samples, so omit `--dataset`.

```sh
cp -R examples/policies/risk "$work/risk"
sed 's/feature.credit_points < 700/feature.credit_points < 720/' \
  examples/policies/risk/pipelines/underwrite.yaml > "$work/risk/pipelines/underwrite.yaml"
codel backtest -p "$work/risk" \
  --baseline-run "$work/baseline" --output "$work/comparison"
```

The terminal shows **3 comparable applications**. Only `loan-2` (score 710)
moves from `APPROVE` to `REVIEW`. The approval rate drops from **66.67% to
33.33%**. Rates include only samples where both policies succeeded.

Per-sample results are in `$work/comparison/results.sqlite` by default.
Use `--output-format jsonl` for JSONL. For further edits, rerun just the
second `codel backtest` command with a new output directory or add
`--overwrite` to replace the comparison and keep the baseline.

## Read the terminal summary

On a terminal, a successful run prints the elapsed time, sample counts,
exclusions, outcome distribution and report path. A comparison also shows
the baseline and candidate counts, change in count, change in share in
percentage points, outcome transitions and changed output fields. The
approval rate appears when either side has an `APPROVE` outcome.

The comparison table and rates use only samples where both sides succeeded.
If none qualify, the summary reports that there are no comparable samples.
An output field can change while the outcome stays the same. Continuous
comparisons also count samples with changed State writes separately.

Differences in numeric types count as structural changes. If any results
differ only in numeric types, the summary splits `changed` into
`numeric_type_only` and `value_changed`. For example, a baseline saved
without a Catalog can infer an integer `5` for a precomputed MAX. A
candidate with a NUMBER contract returns `5.0`. This is one type-only
change and zero value changes. Supply the same Catalog when saving and
replaying to keep types consistent.

Use `--json` for the JSON receipt with the manifest path. This is the
default when stdout goes to a pipe or file. Use `--summary` to capture the
text summary there. Neither flag changes the saved report format.

## Backtest a wide CSV

Pass a UTF-8 `.csv` file directly. Each row contains one request and the
responses it may need. Codel reads the file locally in order, without
provider access or a conversion command. Try the
[fraud samples](../../examples/test/fraud/transfer-verification/samples.csv)
from the repository root.

```sh
work=$(mktemp -d)
target/debug/codel backtest -p examples/policies/fraud \
  --dataset examples/test/fraud/transfer-verification/samples.csv \
  --save-baseline --output "$work/original"
target/debug/codel backtest -p examples/policies/fraud \
  --baseline-run "$work/original" --output "$work/comparison"
```

Expect three comparable decisions and two missing responses. The saved
directory contains the original bytes in `inputs/samples.csv`. Changing
the original CSV after saving cannot change the comparison.

Use `--resources FILE` to derive the contracts in memory from `resources.yaml`.
This checks policy references and types against the intended
deployment. The CSV supplies the actual responses. For example, Risk's
`credit.apply` can run with `feature.credit_points` and
`feature.max_days_late` in the CSV alone. Add
`--resources examples/config/risk/resources.yaml` to check the example contracts.
The saved baseline includes any Catalog supplied, so replay can reuse it.

| Column | Meaning |
|---|---|
| `id`, `as_of` | Required unique nonblank text ID and Unix seconds. Leading zeros in IDs are significant. |
| `amount_cents`, `sender_id`, etc. | Facts. Use `facts.id` or `facts.as_of` for a business field sharing a reserved name. |
| `feature.device_risk_score` | A Lookup value or a precomputed aggregation such as COUNT. For temporal queries supply provider-shaped JSON with timestamp and rows. Derived expressions still execute normally. |
| `list.denied` | Boolean membership result. |
| `graph.links` or `graph.links.count` and `graph.links.complete` | A nonnegative integer count alone means a complete traversal. Set `complete` to `false` for an incomplete traversal. |
| `model.transfer_fraud_risk.probability` | One non-null scalar field of a model prediction. |
| `service.transfer_identity.status` | One field of a successful HTTP 200 response body. Further dots create nested objects. Use the resource ID, omitting the operation name. |

Use comma separators and standard CSV escaping. An empty cell omits a field.
For a top-level STRING fact, use `""` for an explicit empty string.
In a resource cell, `null` means a Lookup miss, a null result for an
aggregation that allows it, or a JSON null in a Service body. For example,
in `feature.device_risk_score`, `89` supplies the score, `null` tells the
policy that no score was found, and an empty cell leaves the call unanswered.
Use `"""null"""` in the CSV for the literal string `null`.

Each policy decodes columns according to its own input contract.
Unknown fields remain strings or are omitted with `--project-facts`.
Invalid or duplicate-key JSON in a structured fact stays text so only the
side requiring a structured value rejects that row.

Use a JSON cell for an object or array fact. For resource cells, use
numbers, booleans or plain text. A cell can also hold JSON, for
example a quoted JSON string to keep a numeric-looking value as text.
Avoid mixing a scalar column with its subfields. Duplicate headers, duplicate
IDs, invalid timestamps, malformed quoting and unequal row widths fail validation.
Name a resource declared by at least one policy. IDs can contain dots.
For example, `service.risk.records.monthly` can supply the `monthly` field
of `risk.records`. If it could also mean `records.monthly` on `risk`,
provide a Catalog that resolves the ambiguity. Codel rejects ambiguous
headers with `E_DATASET` before processing any rows.

Codel validates supplied responses even for skipped calls. If an operation,
declaration or pinned Catalog contract changes, a response valid only for
the old call remains usable by that side. The other side reports `missing`
when it needs an incompatible response. A response invalid for both sides
fails validation. A validation error can identify the physical line and one-based CSV column
(or the first column in a response group), without revealing the cell value.

Each resource column group supplies one response per side per sample.
The first call fixes its identity, including arguments and declaration.
For a Service, adding another operation leaves the original call unchanged.
One side may supply missing Catalog metadata for an otherwise identical
call. Conflicting metadata and different arguments cannot share a response.
For an aggregate, both `5` and `{"aggregate":"MAX","value":5}` inherit
missing type and timestamp information from the first call's Catalog.
A repeated call, a different call on the other side or a required resource
with no value gives `missing` with reason `unrecorded_call`. Unreached resources need no values. For
repeated calls, recorded errors or exact historical evidence, use JSONL.
CSV runs have `dataset_format=csv`, `evidence_tier=csv_scenario` and
`source=sample`. The file cannot prove historical availability.
For State use continuous mode with `--initial-state empty` or a private snapshot. CSV never
supplies State or commit responses, and Actions are never dispatched.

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
cat > "$work/samples.csv" <<'CSV'
id,as_of,operation,grade,term_months
q24,1767225600,credit.rate,B,24
q12,1767225601,credit.rate,B,12
CSV
target/debug/codel backtest --policy "$work/policy" --dataset "$work/samples.csv" \
  --save-baseline --output "$work/original"

rule="$work/policy/rules/term-premium.yaml"
sed 's/+ 100/+ 125/' "$rule" > "$work/edited.yaml"
mv "$work/edited.yaml" "$rule"
target/debug/codel backtest --policy "$work/policy" --baseline-run "$work/original" \
  --output "$work/comparison"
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
`--entry`, `--input` or `--resources`. The baseline always uses its archived files.
If a report file fails its checksum, validation stops with `E_DATASET`
before either policy runs. If the recomputed baseline differs from a saved
decision, `E_REPLAY` identifies the first mismatched line.
Supply `--allow-mock` on both commands for JSONL mocks. CSV scenarios need no flag.
New calls without frozen evidence remain `missing`. Reuse the baseline for
more edits by choosing a fresh output directory or replacing the comparison.

## Repeat a run in the same directory

By default, an existing output directory stops the run with `E_OUTPUT`.
Choose a new path to keep both reports. To replace the comparison from
the previous example, run the same command with `--overwrite`.

```sh
target/debug/codel backtest --policy "$work/policy" --baseline-run "$work/original" \
  --output "$work/comparison" --overwrite
```

The replacement includes the entire report, even if you switch formats.
With `--save-baseline --overwrite`, the old policy and samples in `inputs/`
are replaced too. Keep the original baseline separate when testing new edits.

Codel accepts a new path, an empty directory or a completed Codel report
with no extra files. It refuses symbolic links and directories containing
run inputs. Keep output outside the baseline being replayed.
Older v1 JSONL reports must contain exactly the manifest and five report
files with matching checksums. On macOS and Linux the filesystem must
support atomic directory exchange. If unavailable, choose a new output
path. On Windows, close open report files before replacement. The old report stays
in place during validation and evaluation. Failed or cancelled runs before
publication leave it intact.

## Query a SQLite result

Pass a **directory** to `--output`. The default output contains
`manifest.json` and `results.sqlite`. Only `--save-baseline` adds the
private `inputs/` archive. The CLI includes SQLite. To inspect the result,
verify the database hash in the manifest and use any SQLite reader with
JSON support. The examples use the optional `sqlite3` shell.

Query the comparison from the pricing example above.

```sh
sqlite3 -readonly "$work/comparison/results.sqlite" <<'SQL'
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

Either format can [save or replay a baseline](#save-a-baseline-before-editing-a-policy).
The CLI reads the saved format from the manifest. A new comparison always
defaults to SQLite, even when the baseline was saved as JSONL. To produce
JSONL for a specific run, select it explicitly.

```sh
target/debug/codel backtest --policy "$work/policy" --baseline-run "$work/original" \
  --output-format jsonl --output "$work/export"
cat "$work/export/summary.json"
cat "$work/export/decisions.jsonl"
```

See the [SQLite layout and checksums](../domains/backtesting/design.md#sqlite-results).

## Backtest independent Records

Use `backtest` for a complete per-request comparison. Point `--baseline`
at the original policy and `--policy` at the candidate. Each JSONL line
requires `schema_version: 1`, `kind: "record"`, a unique nonblank string
`id` and the complete original Codel `record`. Preserve numeric types.
Split datasets by original policy revision and recorded Catalog revision.
Use `--resources FILE` for both policies or add `--baseline-resources FILE` for
a different baseline.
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
sqlite3 -readonly "$work/results/results.sqlite" 'SELECT summary_json FROM run_reports;'
```

For a well-formed request object, `explain --record` also saves a
replayable rejection when input validation fails, including decimal
overflow and underflow that violates the input type. The command still
returns `E_INPUT_SCHEMA`. With `--fixture-case`, a replacement supersedes
the entire original field before validation. Malformed JSON and duplicate
keys fail before recording, including in replaced fields. A top-level
array, scalar or null fails before recording with or without fixtures.

Use an existing parent for the output directory. The command validates
and spools the dataset privately, verifies each baseline by strict replay,
then compares the candidate on that request's frozen inputs. It never
loads resource configuration, dispatches Actions or writes production State. A missing
call or ambiguous reply excludes the pair even if the policy handles a Service failure.
A verified baseline rejection counts as a row error, including a numeric
`E_INPUT_SCHEMA` with no observations. Continue with later rows. Reject an
inconsistent tape even if it claims an input error. The same distinction
applies to `diff --records`. Replay alone cannot prove that a Record came
from production.

For automation, use `--json`. On exit 0, read the manifest path from
stdout and verify the listed file hashes.
Check `run_reports.summary_json` for exclusions before comparing decisions.
With `--output-format jsonl`, check `summary.json` before using `decisions.jsonl`,
`errors.jsonl`, `transitions.json` and `coverage.json`.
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
| `backtest` | `destinations_changed` is true in `decisions.diff_json` and its count in `run_reports.summary_json` is 1. |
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
`synthetic_mixed`, even when unused. Inspect `supplement_usage` in
`run_reports.summary_json` for actual usage and `evidence_used` in
`decisions.candidate_json` for the ordered sources of each candidate decision.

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
sqlite3 -readonly "$work/results/results.sqlite" 'SELECT id, candidate_json FROM decisions ORDER BY sample_index;'
```

Use one worker. Each history retains the latest value and revision per
distinct State key in memory. Size runs by the number of keys, including
the initial snapshot. Add `--baseline DIR` to run two isolated histories. Replace
`empty` with a [complete snapshot](../domains/backtesting/roadmap.md#continuous-simulation)
to start with known values. Supply `--resources FILE` when the policy
omits State value types. It applies to both policies unless overridden by
`--baseline-resources FILE`. The manifest records the Catalog revision, initial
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

For a standalone Record with `catalog_revision`, supply the original configuration with
`--resources FILE` to `replay` and `diff --records`. Group records by revision.
Playground exports load the matching contracts automatically. Missing or mismatched contracts prevent replay. Older records without
this field still require exact call and result matches. Supply the original
configuration if it was used to resolve those declarations.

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
`explain --response --profile --resources FILE` invocation. The private
envelope contains the execution ID and projected parameters. The CLI does
not allocate a request ID. A trusted host can supply its own `request_id`
before first delivery.
Check for `plan_error` before delivery. A decision can already have committed
State even if projection failed.

`codel deliver-record --policy POLICY --resources FILE --record PRIVATE_JSON --journal JOURNAL`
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
codel explain --policy baseline --resources resources.yaml --profile --record decision.json
codel replay --policy baseline --record decision.json
codel reverify --policy baseline --record decision.json --resources resources.yaml --atol 0.000001
codel diff --policy baseline --against candidate --records history --target-resources candidate/resources.yaml --gate --report comparison.json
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
resources for review. Use `--resources FILE` to check recorded contracts
offline. Add `--target-resources FILE` to validate a candidate deployment.
This can run live HTTP activation cases and is incompatible with `--offline`.
Successful activation sets `target_resources_validated` to `true` in the report.
The comparison itself uses recorded observations. With `--gate`, errors,
incomparable cases and changes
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
