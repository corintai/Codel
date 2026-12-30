# Continuous State and host integration checks

The [CLI](../../cli/backtesting.md#backtest-continuous-events) and Rust SDK
support ordered Event simulation. [Host checks](#future-acceptance-criteria)
describe further work for Decision and Cognition.

## Continuous simulation

Use `--mode continuous` with `--initial-state FILE` or `--initial-state empty`.
The latter explicitly assumes all keys are absent. A file is a complete
snapshot immediately before the first event, for example

```json
{"schema_version":1,"entries":[{"provider":"moderation_store","state":"strikes","key":"writer-7","value":1,"revision":"r1"}]}
```

Use JSON objects for the snapshot and each entry. Positional arrays and
null entry fields fail validation before the first event.
Validate [typed keys and values](../../../spec/0.1/state.md#declaration),
unique addresses and compatible State declarations across sides. Treat
omitted keys as absent. Reject State observations in event rows in this
mode. Seed one private store per policy from the snapshot with
deterministic revisions. Scope addresses by side, provider, State ID and
typed key. Require matching provider, key definition, key type and value
type for shared State IDs. Check the snapshot against the union of the
declarations. Route State calls exclusively to these stores. An explicit
empty start is a cold-start assumption, never an inferred production snapshot.

Require nondecreasing `as_of`. File order breaks ties. For a historical
ordering claim, Cognition must establish that the snapshot and ordered
stream cover the same keys and interval, including all intervening writes.
Retain the host's ordering evidence. Export delivery order and timestamps
alone cannot establish write order for concurrent requests. With gaps or
unknown ordering, retain the assumed scenario label. The current input
format carries no write-order proof. The CLI and SDK always report
`history=assumed_scenario`, including when a snapshot is supplied.

In the Rust SDK, set `EventPlan.state_groups` to a map from logical store names
to transaction groups when several names share one atomic provider. Unmapped
names each form a separate group. The CLI uses separate groups by default.

Process one request at a time per side because one request can touch
several keys. The engine governs
[commit and failure behavior](../../../spec/0.1/state.md#commit-and-retries).
A private store verifies every baseline revision or absence in the
commit batch before applying any write. Update values, revisions and the
last writer index atomically. An explicit conflict applies zero writes.
A successful commit advances only that side, even when the other side fails.
A confirmed evaluation failure with no commit leaves the store unchanged.
Never roll back a successful side to keep the pair aligned.

If evidence is missing or ambiguous, discard that request's uncommitted
writes. The intended write set may be unknown. Mark that side `missing`, then mark
its remaining rows `blocked` with the first
blocking ID. Apply this rule to the whole side, even for another user,
because a request can read one key and write another. Continue the other
side and preserve row alignment. Abort the run on an uncertain local
commit or store failure. Discard stores on exit.
To reproduce a continuous row, replay the prefix from the initial snapshot.

The [four-request acceptance case](#p3-continuous-state) shows why resetting
every independent request to an empty store would lose historical evidence.

## State reporting

In continuous mode, include `state` per side. For example, this fragment
shows a request that read a value written by the first input row.

```json
{"reads":[{"state":"strikes","writer_index":0}],"staged":["strikes"],"commit":"committed"}
```

Use `writer_index: null` for the initial snapshot or confirmed initial
absence. Record store reads in call order, staged State IDs in step order
and commit status as `committed`, `rejected` or `not_attempted`. For a
comparable continuous pair, set `diff.writes_changed` by comparing committed
address and value maps in memory, ignoring the side namespace and local
revisions. Two empty maps are equal. Reject incompatible shared State
definitions in preflight. Never export the raw keys or values in this diagnostic.

## P3 continuous State

In Rust, preflight unique IDs, call `InitialState::validate(&plan)` and
`EventRow::validate_continuous(&plan, previous_as_of)` on each input, then
call `backtest::run_continuous(plan, &initial, rows, sink, progress, cancelled)`.
Use `InitialState::empty()` or `InitialState::from_json(bytes)?`. Keep sink
output private until success. A failure invalidates the full run.

Use users A, B, A, A in file order at second 1000. Start empty.
Increment a per-user integer by one. Return DECLINE at three or more,
otherwise REVIEW. The baseline counts are 1, 1, 2, 3. Save those baseline
Records for independent comparisons. For continuous runs use the same facts
without State observations.

| ID | Exercise | Required observation |
|---|---|---|
| S1 | Lower only the candidate threshold to two. | Both modes have four comparable pairs. Only index 2 changes from REVIEW to DECLINE. Continuous writer indices are `[null,null,0,2]` per side and every `writes_changed` flag is false. |
| S2 | Restore the threshold to three and change only the candidate increment to two. | Independent replay excludes all four pairs due to unmatched commit arguments. Continuous candidate counts are 2, 2, 4, 6. Only index 2 changes outcome, yet `writes_changed` is true from index 0. |
| S3 | Omit evidence for an extra candidate call at index 1. | Baseline succeeds four times. Candidate statuses are `ok, missing, blocked, blocked`. Both blocked rows reference the ID at index 1, even across users. Exactly one pair enters transitions. The denominator is 1 and 3 rows are excluded. |
| S4 | Fail after staging a write, reject one revision in a two-key commit, then separately inject an uncertain local commit. | Confirmed failures leave all affected keys and writer indices unchanged. The peer retains its successful commit. An uncertain commit or store fault terminates the run with exit 1. |
| S5 | Omit the initial state, supply duplicate addresses or incompatible types, include State observations, or decrease the last timestamp. | Missing initial-state option returns 2. Invalid data or incompatible snapshots fail before evaluation with exit 1. Replaying a valid prefix reproduces each row through its final index. |
| S6 | Repeat S3 with an ambiguous candidate call after staging a write. | The write never commits. The candidate has one success, one `missing` with `ambiguous_observation` and two `blocked` rows. The baseline completes unchanged. |

## Future acceptance criteria

### Decision persistence

| ID | Exercise | Required observation |
|---|---|---|
| D1 | Persist a Codel Record, filter the client response, deploy a new revision and export the earlier request. | The exported Record equals the original, including numeric types and ordered errors or replies. Its revision resolves to the archived policy and strict replay succeeds without the live service. |
| D2 | Interrupt after staging and separately after a successful State write before journal publication. Restart without a client retry. Exercise confirmed, rejected and unknown outcomes. | Reconciliation publishes a confirmed decision exactly once. No duplicate write or reevaluation. Rejected and unresolved proposals remain separate from completed decisions. The original Record is intact. |
| D3 | Keep the event and its digest fixed. Change an unused provider response or a runtime attachment in the private export. Try importing a fixture as production. | Verification against the protected archive rejects altered evidence and untrusted origin before production analysis even if replay succeeds. Clean exports work with or without optional attachments. |
| D4 | Deploy from a mutable directory, replace an import, then expire the acknowledged journal entry after archival. Include a failed evaluation in the selected interval. | The archived bundle still reproduces its revision and the original build is identifiable. The failure remains separately accounted for. Missing evidence is disclosed and never reconstructed from the current directory. |

### Cognition integration

| ID | Exercise | Required observation |
|---|---|---|
| I1 | Import the same authorized export twice, then supply conflicting evidence under the same identity. Separately mismatch the timestamp, revision or result. | One row survives identical redelivery. Each conflict fails import. A decision without replay evidence cannot enter a Record run. |
| I2 | Run a valid child, stop a running child, then test nonzero exit, a missing or altered artifact, wrong input digest and an unsupported manifest version. | The valid result maps to the initiating evaluation. Stop reaches the process. Only verified completed output feeds metrics. Cancellation after publication preserves completion. |
| I3 | Shuffle held-out labels, withhold required labels and supply a run with zero comparable pairs. | ID-based joins survive reordering. Reports disclose exclusions and denominators. Unavailable comparisons never become zero improvement or fixed business rates. |
| I4 | Select 10 distinct requests across two builds of one revision. Six are eligible, one failed, one was rejected, one is pending and one lacks a Record. One submitted pair is ambiguous. Repeat with only completed exports available. | Separate runs by build. Report 10 selected, 4 excluded before submission, 6 submitted, 1 missing in Codel and 5 comparable. With incomplete population data, disclose unknown traffic coverage. |
| I5 | Supply same-second events without trustworthy order or omit an intervening State write. | Continuous simulation uses the declared file order and the report discloses the assumption. It makes no claim to reproduce production State history. |

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-19 | Document continuous State simulation and separate host integration checks. |
