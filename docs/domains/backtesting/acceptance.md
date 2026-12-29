# Offline backtest checks

Run the [test commands](design.md#verification) before comparing results.

## Acceptance criteria

Each phase must pass the common checks, its own cases and all earlier
cases. Test typed rows at the SDK boundary and run the CLI in fresh
directories. Capture the build, input digests, exit status and published
file hashes. Failure or cancellation must leave no new published directory.
See the [host integration proposals](roadmap.md#future-acceptance-criteria) for future checks.

## Common checks

Without a format flag, expect `manifest.json` and `results.sqlite` plus a private
`inputs/` directory only for saved baselines. File counts below refer to
`--output-format jsonl` without a private input archive. Compare every
[SQLite](design.md#sqlite-results) result against JSONL, including each
reconstructed row, diagnostic, report and logical digest. For saved Event
baselines test both replay directions, a modified decision with an updated
file hash, and equal event times in continuous mode. Verify cancellation
leaves no partial report. Check that an ID lookup and pages filtered by
`changed=1` or `outcome_changed=1` use indexes without materializing the
full sides view. Corrupt or truncate a saved JSONL decision file and
expect `E_DATASET` before evaluation. Verify inherited and overridden
registry and input names with both default and custom files present.
Check invalid Feature filter types even on skipped branches. Compare
runtime-bound and Catalog-bound List, Model and State validation, including
preparation and the initial State snapshot.

| ID | Exercise | Required observation |
|---|---|---|
| C1 | Independently reduce N completed rows against the target inventory of each requested policy. | Exit 0. Exactly six files. Version 1 on every JSON file and JSONL row. IDs appear once in order at indices 0 through N−1. One diagnostic per unsuccessful side. All [counting identities](design.md#counting-and-exclusions), coverage, hashes and row counts reconcile. |
| C2 | Repeat on the same build. Stall the first row until the configured window fills. From P2-A compare one and multiple independent workers. | All five data hashes repeat. Admitted but unwritten rows never exceed the window. Each requested policy compiles once per side. |
| C3 | Place a valid `resources.yaml` and Actions with output providers beside the policy. Instrument connector creation, network access, dispatch, recovery and production writes on success, failure and cancellation. | Zero attempts. No facts, raw State keys, observation values or secrets in progress or diagnostics. |
| C4 | Try invalid mode combinations, duplicate IDs or JSON keys, malformed final lines and unsupported dataset versions. | Usage errors return 2 and `E_USAGE`. Dataset errors return 1 and `E_DATASET` with line numbers where applicable. No policy evaluation starts. |
| C5 | Enable progress. Cancel before rename during each phase and separately after rename. Inject a write failure and try replacing an existing directory. | Progress counts fully written rows monotonically during evaluation. Early cancellation returns 130 and `E_CANCELLED`. Late cancellation preserves completion. Publication errors return 1 and `E_OUTPUT`. Existing bytes remain intact. |
| C5a | Repeat a completed run with and without `--overwrite`. Switch formats, cancel, inject a write failure, add an unrelated file or target the active baseline. | Default collision diagnostics name the path and suggest `--overwrite`. Successful replacement removes stale report files. Failed runs preserve prior files. Reject links, unrelated contents and input directories. |
| C6 | Run the existing SDK replay, CLI history and coverage regression suites. | All pass, including legacy command direction, exit codes and the 100-sample limit of `diff --records`. |

## P1 independent records

| ID | Exercise | Required observation |
|---|---|---|
| R0 | Record a request with a counting provider, tracing disabled and a State write. Serialize the Record, reload it and replay offline. Repeat with an evaluation error. | One evaluation per original request. The successful request issues exactly one commit. Both Records round-trip with identical revision, facts, time, limits, observations and result. Replay makes zero live calls. |
| R1 | Compare a successful policy with itself using traced, untraced and legacy Records without a trace flag. Then alter a revision, swap observations with distinct calls, append an unused observation or change the recorded decision. | Clean cases have zero differences and identical paths and hits. Each alteration fails the run with exit 1 and `E_REPLAY`. An exactly reproduced evaluation error remains a row diagnostic. |
| R2 | Record the [manual review fixture](../../../examples/test/fraud/transfer-verification/fixtures.json) without tracing. Wrap it in 101 distinct IDs. Change only [the candidate's review Action parameter](../../../examples/policies/fraud/pipelines/transfer-verification.yaml) to probability 0.90. | All 101 rows retain 0.82 and 0.90 with `fields=["actions"]`. Exactly 101 changes, zero outcome changes and 101 REVIEW → REVIEW pairs. Both sides consume the Model and Service replies. Counts agree with historical diff beyond its 100 samples. |
| R3 | Compare baseline APPROVE to candidate DECLINE. Separately change only a path, then only `set.v` from 1 to 1.0. | One APPROVE → DECLINE transition. The path case leaves `changed=false`. The numeric case gives `changed=true` and `output_fields=["v"]`. |
| R4 | Issue an unrecorded candidate call with a fallback, then process a clean row. Separately run one pair where both sides fail evaluation. | First run has one `missing` with `E_INCOMPARABLE`, baseline result and candidate prefix, then one comparable pair. Second run exits 0 with two diagnostics, one `error`, zero comparable pairs and empty transitions. |
| R5 | Run the [two-score case](design.md#repeated-calls) with tracing on and off. Repeat with a success and a timeout handled by a fallback for the same call. | Baseline remains visible. Candidate is `missing` with `E_INCOMPARABLE`, `ambiguous_observation` and indices `[0,1]`. Neither index is consumed. No candidate decision, coverage, diff or transition. A later independent row still runs. |
| R6 | Compare the two-score policy with itself. Then use scores 7 and 7 and remove one call. Separately rename a step with a unique call. | Self-comparison consumes both positions in order. Equal replies permit the earliest match, index 0. The rename alone can change path diagnostics and leaves the pair comparable. |
| R7 | Replay a fixture. In an untraced Record alter an unused fact or swap two unused responses to identical calls without changing the result. | Replay can still succeed. The run can report `strict_record` but makes no production-origin claim. The protected import check in D3 detects altered evidence. |

## P2-A acceptance

Require C1–C6, R0–R7 and all nine cases below. Test preparation separately
from offline execution. Capture the frozen source fixture, generated
supplement, original Record digest and all six result files on success.
The [SDK cases](../../../packages/codel-sdk-rust/tests/backtest/supplement.rs)
exercise the adapter, both cursors and bounded workers. The
[CLI cases](../../../packages/codel-cli/tests/backtest/supplement.rs)
cover the two-file contract, historical cutoffs, diagnostics and output hashes.
Test names include the applicable case numbers.

| ID | Exercise | Required observation |
|---|---|---|
| P2A-1 | Run [T003](design.md#p2-a-supplemented-records) with tracing on and off. Repeat without the supplement and with a tampered original decision. | With the supplement, exit 0 and one comparable APPROVE → DECLINE pair with exactly the [documented references](design.md#p2-a-evidence-reporting). Baseline reads no supplement. Original bytes and digest stay unchanged. P1 gives candidate `missing/E_INCOMPARABLE`. Tampering fails the run with `E_REPLAY`. |
| P2A-2 | Raise T003's score to 85. Separately reach an unsupplied read with a null guard, then process a valid row. Exercise an unchanged but previously skipped declaration and a derived Feature reading it twice. | At 85 both decline without consuming the extra reply. The gap gives `missing/unrecorded_call`, no candidate decision or transition and no effect on the next row. The derived case uses the engine cache, consumes one supplied dependency and reports `newly_reached`. |
| P2A-3 | Mix Record reads A,B and a supplemental read-only Service X in parallel as A,X,B. Remove X. Try B,A and A,A against one recorded A plus an extra A. Repeat R5 on each sequence and offer a successful supplement for a recorded timeout, null or miss. | Mixed group consumes original indices 0,1 and supplement index 0 in member order. Missing X consumes neither sequence for the group. Reordering and exhaustion stay missing. R5 reports the correct file and indices without fallback. The original timeout, null or miss retains its policy semantics. |
| P2A-4 | Prepare eight distinct accounts with only five visible at 100000. Include a same-second late correction. Try an unprovable snapshot, a future `available_at` and a mismatched call time. | The adapter supplies five and the candidate approves. Late data never enters the count. Unknown visibility produces missing evidence, preserving `E_AS_OF_UNAVAILABLE` when supplied. Invalid times fail preflight with `E_DATASET`, even on a skipped call. |
| P2A-5 | Supply a mock with and without opt-in. With opt-in, skip it, consume it, then add historical evidence for the same call. | Default rejects the file with `E_DATASET`. All opted-in runs containing a mock are `synthetic_mixed`. Usage groups are respectively `none`, `mock`, `historical`. An ambiguous historical match cannot fall through to a mock. |
| P2A-6 | Change only an existing read's argument, then its declaration. Offer the old response alone, then a matching supplement returning the same decision. Separately omit required `device_id` in a valid baseline Record. | Both changes require an exact new response. With it, `source_substituted=true`, `observations_changed=true`, `changed=false`. Missing input gives candidate `error/E_INPUT_SCHEMA` with the original decision visible. |
| P2A-7 | Shuffle a sparse supplement. Try orphan and duplicate IDs, a facts override, a scalar Feature map, missing provenance, incorrect versions and prohibited CLI combinations. | Left join preserves all Record IDs and indices. Gaps matter only when reached. Invalid files give exit 1 and `E_DATASET` with file and line. Invalid combinations give exit 2 and `E_USAGE`. Neither evaluates a policy or publishes output. |
| P2A-8 | Supply State, commit, Action or writable Service entries. Separately reach a new commit with no recorded match and run a candidate that exceeds a recorded evaluation limit. | Prohibited entries fail preflight. The new commit is `missing/E_INCOMPARABLE`. The limit remains enforced with the engine error. No dispatch or production writes. |
| P2A-9 | Combine the score-85 case, T003 and two copies of T003 with distinct IDs. Give the copies a mock count of five and no evidence respectively. Repeat with multiple workers. Change only the skipped count. Rerun P1 without either flag. | Four rows, three comparable, one missing, one change. Usage totals are 2, 1, 1 for none, historical, mock. Repeats satisfy C2. Editing the unused value changes only the supplement input digest among input hashes and leaves the five data hashes stable. P1 retains its v1 fields and data hashes. |

## P2-B independent events

P2-B requires **34 passing cases** covering C1–C6, R0–R7, P2A-1–P2A-9
and E1–E11. Exercise preparation against frozen fixtures, then disable
the resolver and compare through the SDK and CLI. Check engine parity
against direct evaluations using the same inputs, time, budget and
logical responses. Include a mapped Service response and a freshness
failure. Verify the exact Calls generated by the adapter and zero live
dispatches.

| ID | Exercise | Required observation |
|---|---|---|
| E1 | Run the [two quotes](design.md#dataset-contract) with the [premium](../../../examples/policies/risk/rules/term-premium.yaml) raised from 100 to 125. Repeat without a baseline. | Two comparable APPROVE → APPROVE pairs. Only q24 changes, from 650 to 675. q12 stays at 550. Candidate-only gives two successes, null comparison counts and empty transitions. Both runs are `historical_event`. |
| E2 | Use the [parallel queries](../../../tests/policies/parallel-table/registry.yaml) with amount 10, time 1000, a credit timeout and monthly income 20000. Remove the timeout observation. Restore the timeout and make the second reply `E_AS_OF_UNAVAILABLE`. | Complete replies give REVIEW through fallback. The missing credit gives `missing/E_INCOMPARABLE`. The unavailable second reply gives `missing/E_AS_OF_UNAVAILABLE`. Both failures consume zero group indices and give no decision or coverage for that side. The next row runs. |
| E3 | At time 1000 supply a skipped observation available at 1001, then a mismatched `call.as_of`. Prepare a count with a publication at 1000.800. Remove the visibility proof. | Both invalid files fail preflight with `E_DATASET`. The prepared count excludes the late row. Unproven visibility yields no fabricated reply. A reached gap is `missing`, a skipped gap has no effect. |
| E4 | Exercise a veto, an evaluated miss, a repeated Rule match and a guarded skip. Fail input validation on the peer. | Only the successful side contributes coverage. A miss counts only as evaluated. A repeated match yields two hits in the row and one request in coverage. Skipped and unreached targets stay uncovered. The pair has no diff or transition. |
| E5 | Give two identical parallel calls two different ordered replies, then add a third distinct reply. Also try a uniquely matched first member followed by an ambiguous second member at indices 1 and 2. | The first run consumes 0 and 1 in member order. The other runs report `missing/ambiguous_observation` with `candidate_indices` respectively `[0,1]` and `[1,2]` in both diagnostics. Neither failing group advances any cursor. |
| E6 | Supply an unused mock without and with `--allow-mock`. Try Event plus `--supplement` or `--initial-state`, Record without baseline and plain P1 with `--workers` or `--allow-mock`. | Unauthorized mock gives exit 1 and `E_DATASET` with file and line. Authorized mock gives exit 0, `allow_mock=true` and `synthetic_mixed` with no index consumed. Invalid combinations give exit 2 and `E_USAGE`. Every preflight failure starts zero evaluations and publishes nothing. |
| E7 | Supply `[baseline-only List, model.m from m, model.m from alternate]`. Baseline reads the List and `m`. Candidate reads only `alternate`. Return identical decisions. Remove the `alternate` response, then separately compare the same policy twice with an unused eligible entry. | First pair is comparable with indices `[0,1]` and `[2]` and correct source IDs. Both evidence flags are true and `changed=false`. Removing v2 leaves baseline visible and candidate missing. Self-comparison reports actual consumption only. |
| E8 | Run candidate-only with a success, a schema error and an unrecorded read with fallback. Repeat with `--workers 1` and `--workers 4`. | Ordered statuses `ok,error,missing`. Two candidate diagnostics. `total=3`, `error=1`, `missing=1`, `blocked=0`. Verify all [single-policy fields](design.md#counting-and-exclusions), concrete limits, candidate coverage and five identical data hashes. |
| E9 | Process two events for one user at different times, each with its own initial State read and matching commit. Remove the second commit. Separately pass `x=1` to INTEGER and NUMBER contracts. | Each call uses its row time. Both evaluations see their supplied initial State. Missing commit excludes only the second row with `E_INCOMPARABLE`. No external write occurs. The two engines receive independently normalized `1` and `1.0` and the source Event remains unchanged. |
| E10 | Run the [device example](design.md#event-input-projection) in strict mode and with `--project-facts`. Repeat with nested extra fields, a missing required device ID and an invalid declared type. | Strict gives baseline `error/E_INPUT_SCHEMA` and candidate DECLINE. Projection gives APPROVE → DECLINE with `input_fields` of `["/amount"]` and `["/amount","/device_id"]`. Nested projection follows each schema. Missing and invalid required inputs still fail only the affected side. |
| E11 | Read A,B and B,A from `[A,B]`, first as deterministic snapshots, then as ordered calls. Try conflicting snapshots for A, a second use of an exhausted position, a snapshot State read and both matching modes for one Call. | Snapshots yield `[0,1]` and `[1,0]`, `observations_changed=true` and `source_substituted=false`. Ordered reversal and exhaustion give `missing/unrecorded_call`. Conflicts give `missing/ambiguous_observation` with physical indices. Snapshot State and mixed modes for one Call fail preflight. |

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-19 | Keep checks for the three supported workflows together. |
| 2026-12-28 | Cover saved baselines, SQLite queries and offline evidence types. |
