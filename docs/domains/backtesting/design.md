# Offline policy backtesting

[Independent Records](../../cli/backtesting.md#backtest-independent-records)
verify the original decision. P2-A also lets the candidate use supplemental
historical evidence. [Independent Events](../../cli/backtesting.md#backtest-independent-events)
simulate one or two policies from frozen requests. [Continuous Events](../../cli/backtesting.md#backtest-continuous-events)
carry each policy's committed State forward. All four workflows support the
default [SQLite report](#sqlite-results) or an optional six-file JSONL report.

[Recording](#production-recording) · [Architecture](#execution-architecture) · [CLI](#agent-invocation) ·
[Inputs](#dataset-contract) · [Repeated calls](#repeated-calls) · [Outputs](#result-files) ·
[P2-A design](#p2-a-supplemented-records) · [P2-A tests](acceptance.md#p2-a-acceptance) ·
[P2-B design](#p2-b-event-execution) · [P2-B tests](acceptance.md#p2-b-independent-events) · [Acceptance criteria](acceptance.md#acceptance-criteria)

## Background

A policy change can leave every outcome unchanged and still change what
customers receive. In the [pricing example](../../../examples/policies/risk/pipelines/risk-pricing.yaml),
raise the long-term premium from 100 to 125 basis points. Both grade B
requests still receive `APPROVE`. The 24-month quote changes from 650 to
675 basis points, while the 12-month quote stays at 550.

The current `diff --records` report counts changed fields and samples up to
100 changed indices. To investigate every change, an agent needs a stable
request ID, both decisions, the paths that produced them and an explanation
for every excluded request. An agent also needs to know whether each request
started from recorded history or inherited writes from earlier requests.

## Goals

- Reproduce an offline run from immutable inputs with the same evaluator
  used for online decisions.
- Let an agent reconstruct the comparison from per-request results, including
  unchanged decisions, missing evidence and failures.
- Measure the effect of adding a Feature without requiring a historical
  response for a call the original policy never issued.
- Support two questions independently. What would change for each request
  given its original history? What would change if each policy accumulated
  its own State over the same stream of requests?

## Scope

| Owner | Responsibility |
|---|---|
| Codel | Compile and identify policy revisions, generate the original execution Record during evaluation, replay it, simulate offline calls, isolate State, compute differences and coverage, and write versioned results. |
| Corint Cognition | Explore data, investigate risk, generate candidates, prepare time-correct datasets, schedule runs, join outcomes to labels, calculate business metrics, explain changes, produce reports and manage approval and rollout requests. |
| Corint Decision | Deploy and archive approved policy versions, serve online requests, persist Codel-generated Records with host metadata, confirm production effects and authorize exports. |

Each product can use Codel independently. The backtest requires no running
service. It adds no language syntax. The simulation holds incoming
requests and external observations fixed. It cannot predict how users or
external systems would respond to different actions.

## Proposal

### Production recording

**Codel generates the original execution Record. Decision persists it.**
P1 uses the existing [engine Record](../../../packages/codel-engine/src/lib.rs)
unchanged. A file, database or memory buffer can carry the same Record.
There is no mandatory `ExecutionRecord` wrapper.

| Evidence | Producer | Use |
|---|---|---|
| `revision`, `limits`, `facts`, `as_of` | Codel | Select the exact baseline and reproduce its budget, typed inputs and clock. |
| `observations` | Codel | Preserve every issued provider call and its typed success or error in order, including State reads and commit attempts. |
| `trace_enabled`, `trace`, `result` | Codel | Verify the original decision or evaluation error. Keep the SDK's legacy handling of an absent trace flag. |
| Optional [RuntimeRecord](../../../packages/codel-runtime/src/lib.rs) additions | Codel Runtime | Preserve available `feature_freshness` and [`evidence`](../../../packages/codel-runtime/src/evidence.rs) for Feature, Lookup and Model audits. Coverage varies by provider. |
| Deployment and execution metadata | Decision | Link tenant, request ID, deployment, original engine build, policy archive, ordering evidence and commit confirmation to the Record. |

Call [`Policy::record_with`](../../../packages/codel-sdk-rust/src/lib.rs)
once and use its `result` to serve the request. Capture the Record before
filtering the response. Preserve Codel's normalized facts and typed provider
values losslessly, including the distinction between `1` and `1.0`. If a
new contract needs the original wire payload, obtain it separately from
the host for an event simulation. Each policy recomputes its own variables.
Tracing and call-site labels are optional diagnostics.

### Production archive and recovery

At deployment, archive the exact entry points, sources, imports and input
contract that produced the revision, including deployments from mutable
directories. Retain the original build identity per deployment. Verify
that the archived bundle compiles to the recorded revision. Each execution
references that bundle. Archive the Record and host metadata before journal
expiry, under the same access controls as the inputs. Protect the association
between event, complete private evidence and bundle with an independently
retained digest or authenticated export. An event digest alone leaves the
private evidence unchecked.

Codel records the State reads, commit batch and provider replies it
observed. If Decision stages a commit for later execution, the staged
acknowledgment proves only what the engine saw. Decision must confirm the
actual write before publishing the request as committed. If the host crashes
between the write and journal publication, reconcile pending proposals by
their durable operation identity even without a client retry. Publish a
confirmed result once. Keep the confirmation separate from the original
Record. Never rerun the policy to repair an archive.

| Host outcome | Treatment in a production export |
|---|---|
| Successful evaluation with an intact Record and either no State write or a confirmed write | Eligible for the completed-decision cohort. Action delivery receipts are optional and separate. |
| Evaluation error | Retain the failed Record separately when available. It can be replayed for diagnostics. |
| Rejected commit or unresolved proposal | Count each separately and exclude from completed decisions. An unresolved proposal stays pending until reconciled. |
| Completed decision with a missing Record | Count the decision in the source population and exclude it from the Record run. |

Current Decision journal exports cover completed decisions. Capturing
failures, protecting the full archive and reconciling pending writes without
client retries are host integration requirements. Local P1 runs can proceed
independently. Replay never retries a production write. A request's
observations cover only the keys it touched and cannot replace a starting
snapshot in the [continuous simulation](roadmap.md).

### Execution architecture

```text
Codel Engine ── Record ──► Decision storage
                                  │ authorized export
                                  ▼
                              Corint Cognition
                                            │ frozen policies and dataset
                                            ▼
                              codel backtest (CLI)
                              validate and spool input
                                            │ typed rows
                                            ▼
                        Rust SDK · backtest::run
                   ┌────────────────────────┴───────────────────────┐
              baseline session                              candidate session
              replay or simulate                            simulate
                   └────────────── same Codel Engine ───────────────┘
                                            │ ordered pairs
                                            ▼
                             comparison and coverage
                                            │ row sink and final counts
                                            ▼
                       CLI publishes a report ──► Cognition
```

The [Rust SDK runner](../../../packages/codel-sdk-rust/src/backtest/mod.rs)
accepts a pair of compiled policies and a prevalidated stream of typed rows.

```text
backtest::run(plan, rows, sink, progress, cancel) -> codel::Result<RunSummary>
```

| Component | Responsibility |
|---|---|
| CLI input adapter | Resolve policy directories, stream CSV or JSONL into private storage, validate and hash the exact inputs, then supply a rewindable sequence of typed rows. |
| SDK plan | Pin a compiled candidate and optional baseline, their [compatibility findings](../../../packages/codel-sdk-rust/src/catalog.rs), limits, target inventories, mode and any starting State. Reject incompatible mode or snapshot inputs before evaluation. |
| SDK runner | Schedule rows, maintain one session per side and pair results by input index. Check cancellation between rows and at offline call boundaries. |
| SDK offline provider | Match frozen observations in order, except for explicit [Event snapshots](#matching-event-observations). Only a P2-A candidate can read a supplement. Accept no live provider from the caller. |
| SDK comparator and reducers | Extract paths and Rule hits, classify each side, compare the pair and derive counts from the same rows sent to the sink. |
| CLI output adapter | Implement the sink, encode files, translate signals and progress, verify counts and publish the run. Embedded callers can supply their own sink without using the filesystem protocol. |

The [engine](../../../packages/codel-engine/src/lib.rs) shares strict
verification between `Policy::replay` and `replay_traced`. The latter
reconstructs missing traces only after verification. The
[offline driver](../../../packages/codel-engine/src/driver.rs) suspends
at each call or parallel group. The [SDK matcher](../../../packages/codel-sdk-rust/src/backtest/tape.rs)
uses the exact `Call` equality and ordering of `Policy::simulate`. Apply the
[ambiguity check](#repeated-calls) in `backtest`, single-row
`Plan::compare_record`, strict simulation and strict comparison.
Capture consumed
indices and the first unresolved call outside the policy's error handling.
Stop serving calls at that point, suppress any subsequent commit and retain
only the trace prefix before the gap. A fallback cannot turn missing
evidence into success.

The legacy `compare_record` disables candidate tracing, and `simulate`
returns only an error on a missing call. Both APIs retain their behavior.
`execute_batch` uses a single evaluation time for the batch. The runner
passes each row's own time and limits to the [shared evaluator](../../architecture.md#compilation-and-execution).

P1 admits one row at a time. The CLI stores the validated bytes and unique
ID index in a private SQLite database and reads it in insertion order.
Each full trace is released after extracting the row. P2-B shares
P2-A's [bounded worker pool](../../../packages/codel-sdk-rust/src/backtest/workers.rs).
Each worker owns at most one unpublished row. The sink drains results
in input order even when an early row stalls.

### Agent invocation

```sh
codel backtest --policy ./candidate --baseline ./baseline \
  --dataset ./records.jsonl --mode independent \
  --output ./results --progress jsonl
```

`--policy` always selects the policy under test. `--baseline` selects the
reference. This differs from `diff --policy BASE --against CANDIDATE`.
Use the existing CLI policy-directory and input-contract conventions.
Resolve dataset, output and `--supplement` paths from the working
directory. Require a new output directory unless the user requests
[`--overwrite`](../../cli/backtesting.md#repeat-a-run-in-the-same-directory).
Default to `independent` and
no progress stream.

| Phase | Inputs | Mode | Baseline | Question |
|---|---|---|---|---|
| P1 | `record` | `independent` | Required | Can the original decision be reproduced and the candidate evaluated from the same evidence? |
| P2-A | `record` with `--supplement` | `independent` | Required | What changes when the candidate also reads historical data absent from this request's Record? |
| P2-B | `event` | `independent` | Optional | What does each policy return for these facts and per-request observations? |
| P3 | `event` with `--initial-state FILE` or `empty` | `continuous` | Optional | How do earlier State writes change later decisions? |

Require `--policy`, `--output` and either `--dataset` or a
[saved Event baseline](#saved-event-baselines) via `--baseline-run`.
Accept `--output-format sqlite` (default) or `--output-format jsonl` for
either input. Reject unsupported combinations. Never infer a baseline
from the first record, a deployed version or the working directory.
Use `--resources FILE` for offline type
resolution. The CLI projects contracts without opening providers. These
contracts cover both sides unless `--baseline-resources FILE` supplies the baseline separately. Each supplied Catalog revision
appears in the corresponding manifest identity.

The CLI checks the following independent-mode options after identifying
the dataset kind.

| Option | Plain Record | Supplemented Record | Event |
|---|---|---|---|
| `--baseline` | Required | Required | Optional |
| `--supplement FILE` | Absent | Required | Forbidden |
| `--workers N` | Forbidden | 1–64, default 1 | 1–64, default 1 |
| `--allow-mock` | Forbidden | Explicit opt-in | Explicit opt-in |
| `--project-facts` | Forbidden | Forbidden | Optional, default strict |

An illegal combination returns `E_USAGE` and exit 2. Any mock in an
otherwise valid input without opt-in fails preflight with `E_DATASET`
and exit 1, even if no policy reaches it. Neither failure publishes output.

### Dataset contract

A [wide CSV](../../cli/backtesting.md#backtest-a-wide-csv) supplies scenario
Events. Resolve each resource column against both policies' declared IDs
and known fields. Reject multiple valid splits of a dotted name.
Decode each row into facts and a separate map of local responses.
Bind each response to the first effective call for that resource. The two
policies can share it only for identical calls, once per side. For CSV
scenarios, complete missing query metadata or a Model/List projection
from the other side's Catalog only for matching source declarations.
Preserve both sides' known contracts and validate responses against both.
Decode changed or new fact types separately from the archived input.
When a declaration or the resource's pinned contract changes, require a
valid response for at least one side. Recheck the supplied value on each
side, even if the first call already bound it. Service identity includes
only the invoked operation's declaration and the actual call arguments.
For scalar and object aggregates, fill missing response metadata from
the first consuming call. Preserve explicit metadata and the original
numeric representation of an archived unbound baseline.
Mark these responses with `source=sample` and reject this source in JSONL.

For JSONL, read a nonempty UTF-8 file with one object per line. Use a single
`schema_version` and `kind` per file. Require a unique, nonblank string
`id` per request. Preserve it verbatim and assign a zero-based `index` in file
order. Keep labels, segment membership and future outcomes in a separate
Cognition dataset keyed by `id`. Pass only `facts` to the policy as input.

These two event rows exercise the pricing change above.

```jsonl
{"schema_version":1,"kind":"event","id":"q24","as_of":1767225600,"facts":{"operation":"credit.rate","grade":"B","term_months":24},"observations":[]}
{"schema_version":1,"kind":"event","id":"q12","as_of":1767225601,"facts":{"operation":"credit.rate","grade":"B","term_months":12},"observations":[]}
```

- **Record rows** contain `schema_version`, `kind`, `id` and `record`. Embed the
  original [engine Record](../../../packages/codel-engine/src/lib.rs) intact,
  preserving numeric types. It supplies revision, facts, time, limits, ordered
  observations, trace settings, trace and result. Reject overrides. Split a
  journal spanning several baseline revisions into separate runs.
- **Event rows** supply `as_of` as integer Unix seconds UTC, a `facts` object
  and an `observations` array, empty for facts-only requests. Use
  the same pinned SDK execution limits for both sides. Validate facts against
  each policy's own input contract during execution. A schema mismatch on one
  side is a row error and leaves the other side visible.

Compile once per side into fixed SDK snapshots. Validate envelopes, versions,
IDs and order before evaluation. Reject empty files, malformed JSON, duplicate
keys or IDs and mixed formats as run errors with line numbers where applicable.
Stream into a private immutable spool while hashing the input. Use a disk-backed
unique index for large datasets and bounded queues for evaluation and output.
Read the validated bytes throughout the run.

### Importing production history

1. Cognition imports a protected Decision export with `export_replay`
   enabled for an authorized consumer. Verify the private `input_evidence`
   against the [archive](#production-archive-and-recovery) before extracting
   the engine Record. Preserve optional runtime attachments in the archive.
   A filtered client response cannot reconstruct this input.
2. Isolate tenants, deduplicate deliveries by `idempotency_key` and reject
   conflicting events or evidence under the same identity. Check
   `event.revision` and `event.result` against the Record. Require
   `floor(event.decided_at_ms / 1000) == record.as_of`.
   Use `event.request_id` as the row ID. Reject ID collisions within a run.
3. Split by baseline revision and original engine build. Preserve the link
   from each run to its dataset digest, export, deployment, build and bundle
   in Cognition. Pin the candidate separately. Record any change of engine
   build between production and replay in the report.
4. Reconcile the selected population before reporting results. Count
   unique requests by host outcome and disclose missing evidence and
   excluded requests separately from CLI exclusions. If only completed
   exports exist, scope the report to those decisions and mark total
   traffic coverage unknown. Keep the original cohort when supplementing
   candidate reads. Use separate event runs for reconstructed inputs.

### Historical evidence and simulation

For a record, require [strict replay](../../sdk/engine.md#replaying-an-execution)
of the baseline before simulating the candidate. An `E_REPLAY` mismatch
invalidates the run, as it does for historical diff. A recorded evaluation
error that replays exactly is valid evidence of a failed request.
When the original recording had tracing disabled, verify it unchanged
first. Then rerun the baseline offline with tracing, using the original
limits, facts, time and observations. Require the same ordered observations
and result, or fail with `E_REPLAY`. Never infer hits from reasons.

Strict replay checks consistency. A fixture can replay successfully, as
can a modified response that never affects the recorded path or result.
Only an independently verified export establishes production origin.

For an event, each observation wraps one SDK `Observation` as `observation`
and adds `source` (`historical` or `mock`) and `source_id` (immutable snapshot
or fixture identifier). Historical entries also require `available_at` in
Unix seconds. Cognition must establish what was visible at the
[evaluation cutoff](../../../spec/0.1/feature.md#evaluation-time), including
late arrivals. Reject future evidence during validation. A timestamp alone
cannot prove the source was complete. Keep event runs labelled as simulations
even when all supplied responses came from history.

After strict replay for a record, simulate only the candidate. For events,
simulate each requested policy. Each simulation starts with a fresh cursor
over the ordered observations for that request. P2-A adds a second cursor
only for the candidate.

1. Match kind, ID, binding, declaration, typed arguments and `as_of`,
   including Model identity where applicable. Resolve [repeated calls](#repeated-calls)
   before returning a reply. Advance past skipped entries, never reuse a
   response within a side and consume parallel replies in member order.
   Only [explicit Event snapshots](#matching-event-observations) bypass
   cross-call ordering.
2. Supply the recorded success or failure to the engine. An observed miss,
   null or timeout has its usual policy semantics. A missing call yields
   `E_INCOMPARABLE` even if a fallback could produce a decision. Preserve
   `E_AS_OF_UNAVAILABLE` when historical visibility is unavailable. Classify
   both as missing evidence.
3. Record consumed observation indices per side so an authorized caller can
   recover the selected sources. If the policies consume different sources,
   flag this in the row so the caller can separate input changes from logic
   changes. P1 excludes an unrecorded call. Use an explicit [P2-A supplement](#p2-a-supplemented-records)
   for eligible reads or a separate event run for reconstructed inputs.

Disable automatic binding discovery. Never load connectors, refresh a
list, query a database, contact a model service, dispatch or recover
[Action intents](../../../spec/0.1/action.md) or write production State.
This applies to validation, execution and error paths. Cognition must
materialize even read-only simulation sources before starting the run.

### Repeated calls

Suppose the baseline calls `scoring.lookup` twice with identical arguments
and receives scores 1 and 7. It approves using the second score. The
candidate removes one call and approves at 7. The current SDK's first
match would produce a decline. Choosing the other reply would produce an
approval. Neither choice is justified by the remaining call alone.

Use these rules before supplying a response to the simulated policy.

1. Strict replay consumes the next observation positionally. When comparing
   a Record to the same compiled revision with identical inputs and limits,
   use that verified sequence on both sides, including repeated calls.
2. Otherwise consider every exact match after the last consumed index.
   For a parallel group, use `Provider::parallel` to examine the whole
   group. First check that all members can match in order. If they cannot,
   report the first unmatched member in a forward scan and discard the
   group. Otherwise restrict each member to positions that still allow
   all later members to match in order. A backward scan gives these upper
   bounds. Do not infer future sequential calls from a guessed reply.
3. For a single possible position, use it. For several positions with
   structurally identical typed responses (including errors), consume the
   earliest and record its index. This choice establishes a reproducible
   simulation only. It cannot identify a physical invocation or its effects.
4. For differing responses, stop at the first ambiguous call. Emit
   `status=missing`, `code=E_INCOMPARABLE`, `reason=ambiguous_observation`
   and the ordered zero-based `candidate_indices` in the side diagnostic
   and `errors.jsonl`. Use `reason=unrecorded_call` for no match. Retain
   only the verified prefix in `observations_used`. Never expose the
   conflicting values. Apply the same exclusion and State rules as for
   absent evidence.

This conservative rule can exclude a changed policy that would eventually
make both sequential calls. It prevents the first guessed reply from
determining which calls appear later. Step names, source lines and trace
availability never decide a match. Legacy `simulate`, `compare_record` and
`diff --records` keep their existing first-match behavior by default.
Use `--strict-evidence` to opt in when comparing Records with the CLI.

### P2-A supplemented Records

Use this mode when an original decision exists and the candidate reaches a
read for which the Record has no observation. Keep the original request,
baseline revision and result. For example, the baseline approved T003
without reading the device's account count. The candidate declines above
five accounts. Only the candidate needs that count. There is no baseline
value to impute, even when the new policy declares a default.

```sh
codel backtest --mode independent --dataset records.jsonl \
  --baseline ./original --policy ./candidate \
  --supplement ./supplement.jsonl --output ./results --progress jsonl
```

The [SDK](../../sdk/rust.md#supplemented-records)
exposes `backtest::prepare_supplement` for preparation and
`backtest::run_supplemented` for offline comparison. Each `SupplementedRow`
pairs a P1 `Row` with ordered observations, empty for an absent ID.
Both runners share the matcher, decision comparison and reducers.
Without `--supplement` the CLI takes the P1 path for Records.

#### Preparing observations

1. Cognition freezes the authorized export and candidate revision. It pins
   each `source_id` to an immutable snapshot, content digest and derivation
   version. Retain the query, visibility proof and join to the exact export
   for audit. Use a single tenant and request ID namespace per run.
2. During preparation, a Codel SDK adapter verifies the Record and drives
   the candidate offline with the original facts, `as_of` and limits.
   Apply the [same matching rules](#matching-two-observation-sequences)
   to the Record first. For each eligible call absent from the Record,
   use the engine-issued Call to obtain a typed response from Cognition's
   frozen data. Write these extra observations in candidate call order to
   a separate file. Preserve any replies prepared before a gap to locate
   the missing member. Resume only after resolving the whole call group.
   Never predict a path past a gap. The comparison reads only frozen
   files and repeats matching, even for adapter-generated supplements.
3. Materialize only read-only Feature provider calls, Model, List, Graph
   reads and [parallel Service reads](../../../spec/0.1/pipeline.md#25-parallel-reads).
   Enforce eligibility against the compiled candidate. Expressions and
   derived Features execute in the engine with its normal caching and
   error propagation. Supply their provider dependencies. Never inject a
   variable, a Feature cache entry or a replacement `facts` field.
4. If required input such as `device_id` is absent, the candidate's
   contract can fail with `E_INPUT_SCHEMA` before any read. Preserve the
   baseline and count a row error. Use P2-B for a separately reconstructed
   request. State and commit calls remain subject to [P1 matching](#state-and-ordering).
   Use [continuous Events](roadmap.md#continuous-simulation) for evolving State.

The example below expands one JSONL line. At second 100000, T003 has
`amount=15000`, `risk_score=60` and `device_id="D1"`. Both policies decline
first when amount exceeds 5000 and score exceeds 70. Only the candidate
then checks `feature.accounts > 5`. Eight distinct accounts were visible.

```json
{
  "schema_version": 1, "kind": "supplement", "id": "T003",
  "observations": [
    {
      "source": "historical", "source_id": "logins-snapshot-42", "available_at": 99999,
      "observation": {
        "call": {
          "kind": "feature", "id": "accounts", "binding": "logins", "as_of": 100000,
          "args": {"dimension": "D1", "filters": [], "window_seconds": 86400},
          "declaration": {
            "available_at_field": "visible", "dimension": "device_id",
            "dimension_value": "${facts.device_id}", "from": "logins",
            "field": "account_id", "id": "accounts", "method": "DISTINCT",
            "type": "AGGREGATION", "window": "24h"
          }
        },
        "response": {"Ok": {"aggregate": "DISTINCT", "value": 8}}
      }
    }
  ]
}
```

Use the engine's provider wire format for each call. A pushed aggregate
needs its method and value. A scalar `8` fails aggregate validation.
Lookup responses distinguish `{"found":true,"value":8}` from
`{"found":false}`. Temporal Features require rows. For row responses, preserve the source
binding with the snapshot, for example `{"timestamp":"at","rows":[{"device_id":"D1","at":99990}]}`.
Replay reads the recorded field without consulting the current resource configuration. Preserve observed
failures as `Err`. The adapter must validate responses against the
candidate's provider contract before emitting them.

#### Supplement preflight

Apply the [dataset checks](#dataset-contract) to both files before either
policy runs. Left join by exact `id` using the private spool. Preserve the
Record file's order, index and count. A missing supplement row is an empty
sequence. Within a row, preserve physical observation order and zero-based
indices. Require exactly the four envelope keys shown above. Each entry
wraps one typed `observation` with its provenance. Reject duplicate or
orphan IDs, overrides, invalid observation shapes, unsupported operations,
State, commits, Actions and writes. Require a nonblank opaque `source_id`,
a valid source and `call.as_of == record.as_of` for every entry, even unused
ones. Report file and line with `E_DATASET` and exit 1 before evaluation.
Validate Feature filter operands against the compiled operator and the
literal or input field type, including array membership and regex syntax.
Apply the same checks to Events. A valid observation whose arguments
differ from the actual call cannot satisfy it.

- `historical` requires integer Unix seconds `available_at <= record.as_of`.
  This is the availability of the underlying evidence, independent of the
  later computation time. Cognition must apply the [Feature time window](../../../spec/0.1/feature.md#time-windows)
  and visibility cutoff to the underlying rows, including corrections,
  lookup versions and late arrivals. For precomputed replies retain proof
  of the visible inputs and snapshot completeness, including for zero or
  a miss. Verify same-second ordering at source precision when needed.
  Never extend the engine cutoff. If visibility cannot be established,
  omit the reply. Never invent an availability timestamp. When an
  admissible observation explicitly reports `E_AS_OF_UNAVAILABLE`,
  stop at the offline driver boundary before a fallback can mask it.
  Both cases exclude a request that reaches the read. File validation
  alone cannot prove historical truth.
- `mock` identifies a frozen fixture. Omit `available_at`. Require explicit `--allow-mock`
  or reject the file, even for an unused mock. Never generate mocks to
  fill gaps. For Record datasets `--allow-mock` requires `--supplement`.
  Apply the [argument matrix](#agent-invocation) separately to Events.

#### Matching two observation sequences

Strictly replay the original Record first, including trace reconstruction
and the same-revision shortcut. The baseline never sees the supplement.
A replay mismatch still aborts with `E_REPLAY`. For a different candidate
use two independent forward cursors per request, one for the Record and
one for the supplement.

1. Route by **exact Call membership in the entire row** before considering
   cursor positions. Prefer the Record, then historical entries, then
   permitted mocks. Only a read absent from the entire Record may use a
   supplement. A recorded null, miss, timeout or error is evidence. An
   exhausted, skipped or ambiguous match cannot fall through to a lower
   priority source. A call absent everywhere is `missing/E_INCOMPARABLE`.
2. For a [parallel group](../../../spec/0.1/pipeline.md#25-parallel-reads),
   route all members first. Preserve member order within each sequence.
   Apply the [repeated-call rules](#repeated-calls) independently to both
   projections, considering only the winning source for each call. Historical
   and mock entries share the supplement cursor. Check feasibility before
   ambiguity. Report the first failing member in original member order
   within that check. Publish both cursor advances and return replies in
   member order only if the entire group resolves. Otherwise discard both
   tentative advances and keep only the prefix before the group.
3. For Record `[A,B]` and supplement `[X]`, a candidate may call
   `[A,X,B]`. Calling `[B,A]` fails even if the supplement also contains
   `A`. A changed request for the same resource must match its own exact
   call. Preserve `E_AS_OF_UNAVAILABLE` as missing evidence. Continue the
   next independent row with fresh cursors.

### P2-B Event execution

Use P2-B when the original Record is unavailable or when
the request must be reconstructed. Each Event represents one request
at one historical instant. Evaluate the candidate and, if supplied, the
baseline independently. Both decisions are simulations. There is no
recorded decision to verify. Use P2-A to retain a verified baseline.

```sh
codel backtest --policy ./candidate --dataset ./events.jsonl \
  --mode independent --output ./single

codel backtest --baseline ./original --policy ./candidate \
  --dataset ./events.jsonl --mode independent --project-facts \
  --workers 4 --output ./paired --progress jsonl
```

The [Event SDK](../../../packages/codel-sdk-rust/src/backtest/event/mod.rs) keeps `Plan`, `Row`, `run` and `run_supplemented`
compatible. `EventPlan` pins the candidate, optional baseline, input mode,
worker count, mock permission and one `ExecutionLimits` value for both
sides. `EventRow` holds `id`, `as_of`, `facts` and `observations` from the v1 envelope.

| Stage | Contract |
|---|---|
| Prepare | `backtest::prepare_event_observations` takes the plan, request, time and a resolver over frozen data. Return typed observations for the Event file. Existing conforming exports can skip this step. |
| Validate | The CLI checks and freezes the complete dataset. Embedded callers apply the same checks before submitting typed rows. |
| Evaluate | `backtest::run_events(plan, rows, sink, progress, cancel)` takes no resolver. Use one fresh engine evaluation per requested side per row. |
| Publish | Reuse bounded workers, the ordered sink, cancellation and six-file publication. Reduce only the sides present. |

Each evaluation starts with the original Event facts, its own clock fixed
at `event.as_of`, an independent budget, empty caches, private staged
writes and fresh observation positions. Drive the [suspended evaluator](../../../packages/codel-engine/src/driver.rs)
from facts, time and limits. Both `evaluate_tape` and Event execution use
`evaluate_event`. Only the former requires a Record. Event runs bypass
`replay_traced`, the Record same-revision shortcut and the batch-wide
clock in `execute_batch`. An error on one side leaves the other side
runnable. A later event for the same user starts clean.

#### Event input projection

The default `strict` mode passes a separate deep copy of `event.facts`
to each policy's [closed input contract](../../../spec/0.1/context.md#facts-and-results).
An undeclared field can invalidate a baseline even if the candidate
requires it. With `--project-facts`, select fields independently **before**
engine validation using each pinned contract.

1. Recursively retain present declared fields. Preserve existing parent
   objects even if projection empties them. Preserve arrays, order,
   scalar types, nulls and malformed values for validation.
2. Never rename, coerce, default or derive values in the adapter. Each
   engine evaluation performs its own numeric normalization and validation.
   Missing required fields and invalid types remain `error/E_INPUT_SCHEMA`.
3. Keep the original Event immutable. Record each side's `input_fields`
   as sorted JSON Pointers to the supplied fields after selection, including
   object parents and treating an array as one field. These describe the
   input presented to the engine, independent of runtime branch coverage.
   Keep values out of diagnostics. Exclude labels before export in both modes.

For example, consider `{"amount":15000,"device_id":"D001"}`. The baseline
declares only `amount` and approves. The candidate requires both fields
and declines D001. With strict input the baseline fails. With projection
the baseline receives `{"amount":15000}` and the candidate receives both
fields. Removing `device_id` still fails the candidate.

#### Preparing and validating Event evidence

The preparation adapter drives each policy with the same projection,
limits and time used for comparison. Capture the engine's logical `Call`
before [Runtime dispatch](../../../packages/codel-runtime/src/lib.rs).
Cognition resolves that exact request against a pinned source. Return the
typed response or error the provider would deliver to the engine after
routing, response mapping, freshness and commit checks. A raw HTTP body,
SQL row or physical provider name alone cannot establish that result.
Keep source digests, derivation versions and visibility proofs with the
export. Never query live resources to complete missing evidence.

Resume preparation only after a whole call group resolves. Stop that side
at the first gap, preserving the verified prefix and available observations.
Combine the observations into one array with physical zero-based indices.
Share a reply across sides only when the same invocation or deterministic
snapshot is established. Preserve the chronology and multiplicity of
ordered calls. Never duplicate a reply to make both paths match. Validate
the frozen array with the same matcher that comparison uses.

The [SDK adapter](../../../packages/codel-sdk-rust/src/backtest/event/prepare.rs)
passes the exact Call and its zero-based occurrence on that side to the
resolver. Return `None` for unknown evidence. Assign each `EventReply.position`
a stable ordinal within the request, shared across sides. Ordinals may
have gaps. The adapter sorts them into a dense array and rechecks both
sides against it. Conflicting replies at one ordinal or a merged sequence
that silently adds or substitutes a consumed invocation fail preparation
with `E_DATASET`. An ambiguity can shorten the usable prefix.

For example, use the [T003 observation](#p2-a-supplemented-records)
inside an Event with T003's facts and time. Put `"matching":"snapshot"`
beside `source` only when the export proves that the count is fixed.
The Event contains neither a Record nor a supplement envelope.

Validate every entry, including unused entries. Invalid files fail
before comparison with `E_DATASET`, file and line, exit 1 and no publication.

- Require exactly the six [Event envelope](#dataset-contract) fields.
  Each entry has `observation`, `source`, a nonblank opaque `source_id`,
  optional `matching` and source-dependent `available_at`. Validate
  `call.as_of == event.as_of`, typed arguments and response shape.
  Accept a declaration valid for **either** compiled policy, including
  a baseline-only resource or two distinct assets selected by the same local Model ID. In single mode
  validate against the candidate. Reject unknown resources and operations.
  P2-A's candidate-only supplement validator cannot perform this check.
  A valid observation with different arguments remains unused. Only
  a reached call without a match causes a row-level gap.
- Historical evidence requires integer `available_at <= event.as_of`.
  Apply the same [visibility checks](#supplement-preflight) to underlying
  data, reconstructed facts and precomputed answers. At cutoff 1000, a
  row published at 1000.800 is unavailable even if truncation yields 1000.
  Use source precision and the [engine window](../../../spec/0.1/feature.md#time-windows).
  If the source cannot establish visibility, omit the unproven input
  field or reply. Never invent a zero, miss or timestamp. Preserve an
  explicit, admissible `E_AS_OF_UNAVAILABLE`. A mock omits `available_at`
  and requires `--allow-mock`.
- Accept frozen State reads and [commit replies](../../../spec/0.1/state.md#commit-and-retries)
  only for the matching State declarations and typed batch. Validate a
  whole batch against one policy. During execution a commit must match
  the complete engine request including observed revisions,
  keys and proposed values. A missing attempted commit is `missing`.
  A confirmed rejection follows engine error semantics. A Service with
  possible side effects can consume only an ordered frozen reply. Never
  issue a real write, dispatch an Action or accept an Action as a provider call.

#### Matching Event observations

For each side, use the full [Call identity](#historical-evidence-and-simulation)
and the original array indices. A physical entry can be used once per side.
The optional entry field `matching` selects one of two rules.

| Value | Eligibility and behavior |
|---|---|
| `ordered` (default) | Use the forward cursor and [repeated-call rules](#repeated-calls) over ordered entries. Required for State, commits, mocks, invocation-dependent replies and repeated Service invocations. |
| `snapshot` | Allow explicitly deterministic historical reads of Feature, Lookup, List, Graph, Model with a fixed recorded response or a [parallel Service read](../../../spec/0.1/pipeline.md#25-parallel-reads) with a fixed answer. Index by exact Call independently of the forward cursor. Read-only metadata alone does not establish determinism. |

Reject unknown modes, ineligible snapshot entries and mixing both modes
for one exact Call during preflight. For a snapshot, consider all unused
exact positions.
Conflicting typed responses or source identities give
`missing/E_INCOMPARABLE` with `reason=ambiguous_observation` and physical
`candidate_indices`. Equivalent entries consume the earliest unused
position. Exhaustion gives `reason=unrecorded_call`. Never search by ID
alone or fall through to a different matching mode.

With snapshots `[A,B]`, the baseline may consume `[0,1]` and the candidate
`[1,0]`. With ordered entries, the second path lacks an eligible A after B.
In mixed groups, apply ordering bounds only to the ordered members. Resolve
the complete group in member order before delivering any response. Check
feasibility first, then ambiguity and explicit `E_AS_OF_UNAVAILABLE`.
Report the first failing member within each check. On any gap, ambiguity
or unavailable historical evidence, discard all tentative advances and
retain only the prefix before the group. Intercept the failure in the
driver before evaluating the group. An observed timeout is a real response.
Feature timeouts stop evaluation. Service timeouts follow the Service failure rules.

### State and ordering

**Independent.** Each request starts from its own observation history.
Match State reads and commits as recorded calls, including their responses.
Discard all staged or simulated effects at the request boundary. A new commit
without matching evidence is incomparable. Evaluate rows concurrently within
a bounded window and emit them in input order.

**Continuous.** Use Event options with one worker, an explicit initial
state and no State observations. See [ordered simulation](roadmap.md#continuous-simulation)
for snapshot validation, isolation, commit rules and missing evidence.

### Saved Event baselines

[Save a single-policy Event run](../../cli/backtesting.md#save-a-baseline-before-editing-a-policy)
to reuse its samples after the policy directory changes. Only an explicit
`--save-baseline` adds a private `inputs/` directory alongside the
report files. Publish them together. The manifest adds `saved_baseline` with
`schema_version=1` and `policy_sha256` for `inputs/policy.json`. This
file holds the entry and input names, input schema text, imported sources
including the registry, and optional offline Catalog. For [wide CSV scenarios](../../cli/backtesting.md#backtest-a-wide-csv)
the archive contains `inputs/samples.csv` and the manifest declares
`dataset_format=csv`, `evidence_tier=csv_scenario`. The digest
`dataset_sha256` covers that file or `inputs/events.jsonl` byte for byte.
`initial_state.sha256` covers `inputs/initial.json` for a warm start.

With `--baseline-run DIR`, verify all report file hashes before evaluation.
Reject a mismatch with `E_DATASET`. Compile the old policy from the saved
sources. The candidate inherits the saved entry and input paths relative
to its own root, unless independently overridden. Validate the recorded
inputs and recompute the old side. Recheck the dataset bytes consumed by
replay and finish all baseline checks before reporting the publish phase.
For every sample require the saved index, ID, clock, status
and full side result to match. A row mismatch fails with `E_REPLAY` and a
one-based line number. Never publish a partial comparison. A new run uses
the current engine and may fail verification across engine changes. Its
manifest adds `baseline_run.run_id` and `baseline_run.manifest_sha256`
for the original run. Keep the trusted baseline separately. Hashes alone
cannot authenticate its origin.

### Result files

In JSONL mode treat the six files as one versioned result. Top-level JSON objects and each JSONL
row carry integer `schema_version: 1`. Readers ignore additional optional
fields and reject unsupported versions. Breaking changes to fields,
classification or counting require a new version.

| File | Contents |
|---|---|
| `decisions.jsonl` | One row per input in order, with both side results where requested, paths and differences. No sampling. |
| `errors.jsonl` | One entry per unsuccessful side, ordered by index then baseline before candidate. Include `index`, `id`, `side`, `status`, `stage`, `code` and, when applicable, resource kind and ID, `reason`, `candidate_indices` or `blocked_by`. Empty on a clean run. |
| `summary.json` | Request counts by comparison status, decision and outcome changes, side status counts and policy compatibility findings. |
| `transitions.json` | `pairs` of `from`, `to`, `count` including unchanged outcomes, plus before and after outcome counts over the same pairs. |
| `coverage.json` | Per side and target kind, report `total`, `covered`, `missed` IDs and per-target request counts. Include Rule match counts separately. |
| `manifest.json` | Completion marker, run identity, pinned inputs, versions and artifact checksums. Publish last. |

A successful paired Event row for the first quote illustrates the wire
format. It is expanded for readability. Store it on one line on disk.

```json
{
  "schema_version": 1, "index": 0, "id": "q24", "as_of": 1767225600,
  "status": "comparable",
  "baseline": {
    "status": "ok", "observations_used": [], "evidence_used": [],
    "input_fields": ["/grade", "/operation", "/term_months"],
    "decision": {
      "outcome": "APPROVE", "actions": [{"action":"PRESENT_QUOTE"}],
      "reasons": [{"code": "QUOTE_AVAILABLE", "visibility": "INTERNAL"}],
      "set": {"rate_bps": 650}
    },
    "path": ["registry/10", "step/risk_pricing/check", "rule/grade_a_rate",
             "rule/grade_b_rate", "rule/rate_term_premium", "row/price_offer/0", "row/risk_pricing/0"],
    "hits": ["grade_b_rate", "rate_term_premium"]
  },
  "candidate": {
    "status": "ok", "observations_used": [], "evidence_used": [],
    "input_fields": ["/grade", "/operation", "/term_months"],
    "decision": {
      "outcome": "APPROVE", "actions": [{"action":"PRESENT_QUOTE"}],
      "reasons": [{"code": "QUOTE_AVAILABLE", "visibility": "INTERNAL"}],
      "set": {"rate_bps": 675}
    },
    "path": ["registry/10", "step/risk_pricing/check", "rule/grade_a_rate",
             "rule/grade_b_rate", "rule/rate_term_premium", "row/price_offer/0", "row/risk_pricing/0"],
    "hits": ["grade_b_rate", "rate_term_premium"]
  },
  "diff": {"changed": true, "outcome_changed": false, "fields": ["set"],
           "output_fields": ["rate_bps"], "path_changed": false, "hits_changed": false,
           "observations_changed": false, "destinations_changed": false, "source_substituted": false}
}
```

The row flag `diff.destinations_changed` compares the ordered logical
destinations of emitted Actions. The summary counts comparable rows with
this flag under `destinations_changed`. The corresponding count in
[`diff --records`](../../cli/backtesting.md#compare-action-destinations)
is `effects.fields.destinations`. A routing change alone leaves `changed`
at zero. Neither command verifies physical delivery.

Use the engine decision verbatim. Share structural equality with
[historical diff](../../../packages/codel-cli/src/history.rs). Object key
order is immaterial. Array order, missing versus null and integer versus
floating-point values matter. For example, `set.v` changing from `1` to
`1.0` counts as a change even though the SDK test fixture comparator
accepts both. When any decision changes only in numeric representation,
the summary reports that subset as `numeric_type_only` and the remaining
changes as `value_changed`, preserving the structural total. Compare `outcome`, `reasons`, `actions` and `set` in that
order, including ordered Action IDs and every parameter. List changed
top-level keys of `set` in sorted order. Set `observations_changed` when
the ordered lists of consumed indices differ, including the [source of
each index in P2-A](#p2-a-evidence-reporting). Path, hit, observation and
State differences alone leave `changed` false.

Derive `path` from the ordered trace using the
[SDK target IDs](../../../packages/codel-sdk-rust/src/coverage.rs) shared
with `test --coverage`. Include
repeated visits and mark guarded skips with a `skipped/` prefix. Record
`hits` in execution order, including repeated and zero-point matches.
Count a target at most once per successful request per side, including
successes whose peer failed. A Rule miss counts as evaluated. A skipped
target counts as neither evaluated nor matched. Use each compiled policy's
own target inventory, including never-reached targets. Path and hit flags
compare sequences of IDs, so a rename can change them.

For an unsuccessful side omit `decision`, include the diagnostic code and
retain available path, hits and observation indices up to the failure.
For a missing call include its kind and resource ID when present, excluding
arguments. Blocked sides have empty paths, hits and observation indices,
code `E_BLOCKED` and `blocked_by` identifying the first missing request.
Preserve both side diagnostics when both fail.

### P2-A evidence reporting

Keep the six v1 files. Add the following fields only in supplemented runs.

- On each side, keep `observations_used` as original Record indices. Add
  `supplement_used` as supplement indices and `evidence_used` as the ordered
  interleaving of both lists. Each reference has `source` (`record`,
  `historical` or `mock`) and `index`. Include `source_id` for supplemental
  entries. Baseline `supplement_used` is always empty. Preserve consumed
  prefixes on failure. For ambiguous matches add `index_source` (`record`
  or `supplement`) to both diagnostics so `candidate_indices` identify
  physical positions unambiguously.
- For a comparable pair compare the ordered source-tagged references for
  `diff.observations_changed`. Equal numeric indices in different files
  identify different observations. Only decision fields affect `changed`.
- Set each supplemental reference's `classification` to `added` if the baseline lacks the
  resource, `newly_reached` if the same declaration existed but this
  Record has no call to it, or `substitution` if its declaration changed
  or the Record contains a different call for that `(kind,id)`. Flag
  `candidate.source_substituted` if any substitution occurred. Retain
  policy compatibility findings separately. A changed argument alone
  can cause substitution even with identical resource declarations.
- In `summary.json`, partition rows by candidate consumption into
  `none`, `historical` and `mock` under `supplement_usage`. Any consumed
  mock wins, followed by any historical supplement. Count `total`,
  `comparable`, `incomparable`, `changed` and `source_substituted` per
  group, including excluded rows by their consumed prefix. Each of the
  first four columns sums to the corresponding run count. Substitution
  is a subset, never a fourth group.

For T003 the only candidate reference is
`{"source":"historical","index":0,"source_id":"logins-snapshot-42","classification":"added"}`.
Both original index lists are empty. The candidate has `supplement_used=[0]`,
`source_substituted=false` and the pair contributes one APPROVE → DECLINE
transition. Cognition can attribute a decision change to the added check
only after isolating that change on a common cohort. Report exclusions,
substitutions and mock scenarios separately. Assess business outcomes
using mature labels and disclose the denominator for each comparison.

### P2-B Event results

Keep the [six-file protocol](#result-files). On each evaluated side include
`input_fields`, `observations_used` and `evidence_used`. For every consumed
index, record `index`, `source`, `source_id` and the effective `matching`
in call order. Excluded sides retain only verified prefixes. An unused
entry never appears, even for two identical policy revisions.

For comparable pairs, `diff.observations_changed` compares the ordered
references. Add `diff.source_substituted` to distinguish a change in
evidence for a shared resource from skipping, adding or reordering reads.
Group consumed reads by kind and logical ID, including operation for
Services. Within each group pair identical reads one for one by full Call,
source kind, source ID and typed reply, regardless of order. Set the flag
if a group still has unmatched reads on **both** sides. Additions or
skips alone do not set it. Compare sensitive fields in memory only. For
example, changing `model.m` from `from: m` to `from: alternate` sets both flags. Reversing
two distinct unchanged snapshots sets only `observations_changed`.
Neither flag by itself changes the decision or proves a business cause.

The Event manifest pins `dataset_kind=event`, `mode` (`independent` or `continuous`),
`input_mode` (`strict` or `project`), `allow_mock`, the actual
`max_evaluations` and `max_provider_calls` in `limits`, and the revision
and input-contract digest of each supplied policy. Use the SDK defaults
unless limits are explicitly pinned in the plan. Apply the
[evidence tiers](#reproducibility-and-process-lifecycle) to all supplied
observations. Cognition reports actual mock consumption, substitutions
and exclusions separately when interpreting results. Continuous manifests
include `history=assumed_scenario`, `ordering=assumed_file_order` and
`initial_state` with `kind=empty`
or `kind=snapshot` and `sha256`. See [State reporting](roadmap.md#state-reporting)
for per-row effects.

### Counting and exclusions

A side has status `ok`, `error`, `missing` or `blocked`. For paired requests
use the first applicable row below. Only comparable pairs have a `diff`.

| Condition | Row status | Included in transitions |
|---|---|---|
| Both sides returned decisions | `comparable` | Yes |
| Either side has an evaluation error | `error` | No |
| Either side lacks required evidence or a response is ambiguous | `missing` | No |
| The remaining pairs have a blocked side | `blocked` | No |

`total` counts submitted rows. Cognition accounts separately for requests
excluded [before submission](#importing-production-history). Use the same
inclusive `incomparable` count as historical diff. Ambiguity can reduce the
number of comparable pairs relative to that command. Side diagnostic counts
may exceed the number of excluded requests.

In every mode, `denominator`
counts comparable pairs, or successful decisions for a single policy.
`excluded` counts each other row once, even when both sides failed.
A denominator of zero means no comparison is available.

For comparable pairs, `fields_changed` counts requests per changed
decision field and `output_fields_changed` counts them per changed
`set` key. Omit zero entries. One request can change multiple fields.
Count `path_changed`, `hits_changed` and `observations_changed` separately.
These counts and maps are null in a single-policy run. Paired Event and
supplemented Record summaries also count `source_substituted` among
comparable pairs. Continuous summaries repeat `history=assumed_scenario`
and count comparable pairs with `writes_changed` (null in single mode).
A change in writes alone leaves the decision count unchanged.

```text
total = comparable + incomparable
incomparable = error + missing + blocked
comparable = changed + unchanged = sum(pairs.count)
outcome_changed = sum(pairs.count where from != to)
```

For the two quotes, the only transition is `APPROVE → APPROVE` with count 2.
The corresponding `summary.json` makes the price change visible.

```json
{
  "schema_version": 1, "total": 2, "comparable": 2, "incomparable": 0,
  "error": 0, "missing": 0, "blocked": 0,
  "changed": 1, "unchanged": 1, "outcome_changed": 0,
  "baseline": {"ok": 2, "error": 0, "missing": 0, "blocked": 0, "outcomes": {"APPROVE": 2}},
  "candidate": {"ok": 2, "error": 0, "missing": 0, "blocked": 0, "outcomes": {"APPROVE": 2}},
  "compatibility": {"input_changed": false, "requires_review": false, "resources": []}
}
```

Each side's `outcomes` counts its own successes. Use only the transitions report
for paired distributions. Zero comparable pairs give empty paired
distributions and no change rate.

**Single-policy runs.** Publish all six files in JSONL mode. Use the candidate status
as row status and omit `diff`. Omit `baseline` from decisions, summary,
coverage and manifest. Emit diagnostics only for unsuccessful candidate
rows. In the summary set `comparable`, `incomparable`, `changed`, `unchanged`,
`outcome_changed` and `compatibility` to null. Use candidate counts for
`error`, `missing` and `blocked`. Require
`total = candidate.ok + error + missing + blocked`. For independent
Events `blocked=0`. In `transitions.json` use `pairs=[]`, `before={}` and
`after={}` alongside `schema_version`. Retain the candidate's outcome
distribution and coverage even when there is no baseline.

### SQLite results

The [default SQLite report](../../cli/backtesting.md#query-a-sqlite-result)
publishes one immutable run per directory with `manifest.json` and
`results.sqlite`. The original input spool stays private. A single writer
inserts rows in order into a transaction in staging, builds partial
indexes for changed samples, changed outcomes and errors, checks counts and database
integrity, and closes the database before hashing and publishing.
A completed report requires no SQLite sidecar files.

Require `output_format` in the manifest. SQLite format requires `sqlite_schema_version=1` and a matching
`PRAGMA user_version`. Verify `files["results.sqlite"]` against the bytes
before opening the database read-only. Use SQLite with STRICT tables and
JSON functions. Reject unknown formats and schema versions.

| Relation | Contents |
|---|---|
| `samples` | One row per request. `sample_index` is the zero-based primary key, `id` is unique. Also includes `as_of`, pair or single status, both available outcomes, `changed` and `outcome_changed`. Flags are 0 or 1 for comparable rows and NULL otherwise. |
| `decisions` | View over samples with `baseline_json`, `candidate_json` and `diff_json`. Parse each non-NULL value as the corresponding complete object in a v1 decision row. SQL NULL means the key is absent. |
| `sides` | One row per evaluated or blocked side, with status, optional code, path, hits, decision and reconstructed `side_json`. |
| `errors` | `error_json` stores the complete v1 diagnostic for each unsuccessful side. Read in `sample_index, side` order. |
| `run_reports` | A single row with `summary_json`, `transitions_json` and `coverage_json`. Preserves all target IDs including unvisited ones. |
| `side_results`, `diffs`, `payloads` | Internal references to exact JSON fragments. Repeated paths, hits, decisions, remaining details and differences can share storage. A bounded dictionary limits memory. Payload IDs carry no cross-run identity. |

Use `ORDER BY sample_index` even when event times coincide. Each side
retains its own paths, evidence and state when decisions match. A router
skipped by its guard takes the fallback edge without covering the
default route. Count a default route only when the router ran.

For both formats, `decisions_sha256` hashes the logical v1 decision rows in
input order, one compact UTF-8 serde_json value followed by LF per row,
recursively sorting object keys and preserving array order. This is
separate from checksums of the actual files. Preserve numeric types and
distinguish a missing field from an explicit JSON null. On replay, validate
the saved file hashes, reconstruct one prior decision at a time, check it
against the recomputed side and verify the logical digest for both formats.
The new output defaults to SQLite regardless of the saved format.

Only the manifest carries `executed_at` (UTC Unix milliseconds at run
start) and `duration_ms` (elapsed whole milliseconds on a monotonic clock
through output checks, before the final manifest write and rename).
These are run measurements. The evaluation clock for each sample remains
`as_of` in UTC Unix seconds. Runtime measurements never affect comparisons.

### Reproducibility and process lifecycle

The manifest includes `run_id`, `status`, dataset kind, mode, row count,
backtest CLI and engine build identifiers, and each policy's language version,
revision and input-contract digest. Pin the execution limits or identify
them as embedded in records. Include SHA-256 hashes of dataset bytes,
policy sources including imports, the initial snapshot or explicit empty
choice, and each other result file. P2-A also pins `supplement_sha256`
over the exact file bytes, `supplement_rows`, `supplement_observations`
and `allow_mock`. Set `evidence_tier` by the supplied inputs, independently
of actual consumption in [P2-A](#p2-a-evidence-reporting) and [P2-B](#p2-b-event-results).

| Inputs | Tier |
|---|---|
| Replayed Records only | `strict_record` |
| Replayed Records with a historical supplement, even if unused | `supplemented_record` |
| Independent Events without mocks | `historical_event` |
| Continuous Events without mocks | `continuous_scenario` |
| Any supplied mock, even if unused | `synthetic_mixed` |

Consumers must reject unknown tiers before analysis. A [fixture-generated Record](../../../packages/codel-sdk-rust/src/fixtures.rs)
can also qualify as `strict_record`. Cognition verifies production origin
and retains the original build identity separately. Run hashes cover the
files used here and cannot establish where their contents came from.
Identify consumed source IDs separately. Keep clocks, worker counts and
run IDs out of decision rows.
For identical builds and pinned inputs, stable ordering and serialization
must produce identical hashes for the five default data files and the same
logical decision digest across both output formats.

Write privately to a fresh staging directory alongside the destination.
Flush results, write a `completed` manifest and atomically rename without
replacement by default. For an explicit overwrite, check the target layout
and manifest before evaluation and again before publication. On macOS and
Linux, exchange directories atomically and clean up the previous report
in staging. On Windows, move the previous report aside and restore it if
the final rename fails. Report the recovery path if restoration also fails.
Before accepting a result, the caller checks exit status,
manifest version, input identities, file hashes and row counts. Restrict
access to inputs, staging files and results. Decisions may include internal
reasons or sensitive outputs. Exclude raw facts, observation values,
variable assignments and provider secrets from progress and diagnostics.

With `--progress jsonl`, emit versioned events on stderr, for example

```json
{"schema_version":1,"type":"progress","run_id":"run-7","phase":"evaluate","processed":1,"total":2}
```

Use phases `validate`, `evaluate` and `publish`. Allow a null total during
validation. Report fully written rows at 0, every 1,024 rows and completion. After publication,
print the [summary](../../cli/backtesting.md#read-the-terminal-summary) on
terminal stdout or with `--summary`. Use the transition counts for both
columns so the denominator excludes failed pairs. With `--json` or redirected
stdout by default, emit one final JSON object with `schema_version`, `run_id`,
`status` and the manifest path. Show destination errors with the path and
remedy on interactive stderr. With `--json`, `--progress jsonl` or redirected
stderr, include `output` and `message` in the JSON diagnostic for those errors.
Return other structured failure diagnostics on stderr
with `type: "error"`, `stage` and `code`. Preserve original engine codes.

| Exit | Meaning | Example code |
|---|---|---|
| 0 | Completed, possibly with excluded requests | See row diagnostics |
| 1 | Run failed during validation, compilation, replay, evaluation infrastructure or publication | `E_DATASET`, `E_REPLAY`, `E_OUTPUT` |
| 2 | Invalid arguments or unsupported combination | `E_USAGE` |
| 130 | Cancelled before publication | `E_CANCELLED` |

On SIGINT or SIGTERM stop scheduling work, discard pending evaluations and
clean up private files. A synchronous evaluation may run until the next
call boundary or completion. Check cancellation again before publishing.
The atomic rename marks completion. A failure or
cancellation before it never publishes results. Ignore abandoned staging
directories after a crash. Retry with the original pinned inputs. Cognition
decides whether exclusions make a completed run unsuitable for analysis.

## Impact

The SDK owns execution and statistics. The CLI owns the versioned file
protocol. Keep existing `replay`, `diff`, `test` and SDK behavior compatible.

| Phase | Delivery boundary |
|---|---|
| P1 | Independent comparisons on existing Records, repeated-call checks, all six artifacts, progress, cancellation and atomic publication. |
| P2-A | Independent Records with candidate-only supplemental reads, per-call provenance and bounded parallel execution. |
| P2-B | Independent Events, optional input projection, ordered and snapshot matching, candidate-only and paired results. |
| P3 | Continuous Events with private State, atomic commits and ordered provenance. |

Connect Cognition's `EvaluateStrategy.backtest` at the first phase that
supports its inputs. If only business events exist, use P2-B. Resolve policy
directories and bind `evaluation_id` to the child process, `run_id` and
manifest. Forward progress and make `stop` signal the child and wait for
exit. Verify the published result before marking the job complete.

Cognition joins held-out labels by ID, reports denominators, exclusions
and label maturity, and separates simulation from verified history.
Replace fixed rates with measured results. Return unavailable when evidence
is insufficient. A completed run never automatically approves deployment.

## Verification

Run the [SDK cases](../../../packages/codel-sdk-rust/tests/backtest.rs),
[CLI integration tests](../../../packages/codel-cli/tests/backtest.rs),
[Event cases](../../../packages/codel-cli/tests/backtest/events.rs)
and [publication fault tests](../../../packages/codel-cli/src/backtest/tests.rs)
from the workspace root. The last command includes legacy regression suites.

```sh
cargo test --locked -p codel -p codel-cli --test backtest
cargo test --locked -p codel-cli --bin codel backtest
cargo test --locked -p codel-engine -p codel -p codel-cli
```

See the [acceptance criteria](acceptance.md) and [P3 cases](roadmap.md#p3-continuous-state) for supported workflows.
[Future checks](roadmap.md#future-acceptance-criteria) cover proposals.

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-28 | Define reusable Event baselines, SQLite results and comparable change counts. |
| 2026-12-22 | Map the destination flag and counts to historical diff reports. |
| 2026-12-22 | Share ambiguity checks with strict SDK and CLI operations. |
| 2026-12-22 | Report logical Action destination changes separately from decision changes. |
| 2026-12-19 | Separate runnable checks from proposed continuous simulation. |
| 2026-12-18 | Require a compiled parallel read for Service snapshots and supplements. |
| 2026-12-18 | Distinguish Model deployments by logical asset in the paired example. |
| 2026-12-17 | Implement independent Event runs in the SDK and CLI. Link the frozen-input tests and document resolver positions. |
| 2026-12-17 | Specify P2-B Event preparation, input projection, exact snapshot matching, source reporting and E1–E11 release checks. |
| 2026-12-17 | Implement P2-A preparation, supplemented Record comparison, CLI preflight and ordered publication. Link the acceptance suites. |
| 2026-12-17 | Define P2-A candidate supplements, source precedence, historical visibility, reporting and nine acceptance cases. Reserve P2-B for independent events. |
| 2026-12-17 | Implement P1 independent Record comparisons, document the offline driver and link the SDK and CLI acceptance tests. |
| 2026-12-17 | Keep the engine Record compatible, distinguish replay from production provenance and exclude ambiguous observations with auditable counts. |
| 2026-12-17 | Separate Codel execution recording from host persistence and production commit confirmation. |
| 2026-12-17 | Key exported decision rows by the original request ID. |
| 2026-12-17 | Check isolation with provider-bound Action declarations. |
| 2026-12-17 | Finalize the SDK runner, evidence and State isolation contracts, CLI publication and phased acceptance criteria. |
| 2026-12-17 | Compare structured Action intents without dispatch. |
| 2026-12-16 | Propose offline backtesting, per-request evidence and the Cognition integration boundary. |
