# Codel Engine

The engine evaluates compiled policies against request facts and
registered providers. The [engine tests](../../packages/codel-engine/) cover short-circuiting, Ruleset
totals, shared variables and [decision results](../../spec/0.1/overall.md#decision-results).

## Trace and replay

The engine owns trace recording and the format of replay records. The SDK
lets applications enable tracing, retrieve a trace and request replay.
The CLI uses the SDK to explain a decision. The host controls access,
redaction, retention and storage. Policies cannot read trace data.

### Recording an execution

Capture observations as the engine evaluates the policy. Never evaluate
an expression or call a provider just to populate a trace.

| Execution event | What to record |
|---|---|
| Router selects an edge or veto stops evaluation | Record the chosen edge or stopping hit. Omit call and match records for unvisited work. |
| A reached call has a false guard | Record the skip without evaluating the callee. |
| A parallel group runs | Capture every GET reply in member order, including failures. Replay that order without dispatching live requests. |
| A Table matches | Record its ID, selected row index and any applied assignments. |
| A Rule runs | Record the call path, Rule ID and match or miss. A zero-point match is a hit. Record score contributions only where scoring applies. |
| Variables or State change | Distinguish committed variable assignments, staged State writes and the final commit outcome. |
| A resource is read again | Distinguish a new invocation from reuse of an earlier observation. |
| A row is selected or evaluation fails | Identify the selected row or the failing operation and [diagnostic](../../spec/0.1/errors.md). Never derive public reasons from Rule hits. |

### Replaying an execution

Use the same policy revision, request contract, facts, [evaluation time](../../spec/0.1/feature.md#evaluation-time)
execution limits and ordered provider observations, including failures and recorded commit
outcomes. A diagnostic trace alone may omit data needed for replay.

Recompute staged State values without committing them. Never call live
providers, dispatch actions or fill gaps with current data. Return the
engine diagnostic `E_REPLAY` if required records are missing or inconsistent.

New records carry a `trace_enabled` flag. When tracing was enabled,
deleting events makes replay fail. For older records without the flag,
the engine infers the setting from the events. Replay checks consistency.
Hosts that require proof of origin must also protect the stored record.

If a parallel provider returns the wrong number of replies, the engine
discards the ambiguous batch and records an `E_PROVIDER` failure for
each issued call. Replaying this record reproduces the provider failure.

Replay diagnostics belong to the engine API. Pass `E_REPLAY` through
the SDK and CLI separately from policy compilation and evaluation errors.

### Engine test cases

- Run a zero-point veto hit with tracing on and off. Both runs must stop
  at the same Rule with identical provider calls, writes and decision.
  The trace must contain the hit and no evaluation of the following Rule.
- Replay a decision with State writes. Reproduce the recorded commit
  outcome without contacting the provider or persisting changes.
- Remove a required observation. Replay must fail with `E_REPLAY` without
  querying a live source.

## Embedded SDK methods

| Language | Detailed recording | Catalog validation | Offline simulation |
| --- | --- | --- | --- |
| Python | `record_detailed` | `check_catalog` | `simulate` |
| JavaScript and TypeScript | `recordDetailed` | `checkCatalog` | `simulate` |
| Java | `recordDetailed` | `checkCatalog` | `simulate` |
| Go | `RecordDetailed` | `CheckCatalog` | `Simulate` or `SimulateWithCatalog` |

For a Record with `catalog_revision`, supply the exact original Catalog
to verify the baseline. The Catalog applies only to that replay. Existing
calls without a Catalog continue to work for unpinned Records.

| Language | Replay with an offline Catalog |
| --- | --- |
| Python | `policy.replay(record, catalog=catalog)` |
| JavaScript and TypeScript | `policy.replay(record, catalog)` |
| Java | `policy.replay(record, catalog)` |
| Go | `policy.ReplayWithCatalog(record, catalog)` |

Detailed recording runs the policy with its configured providers and returns
a Record alongside pipeline and feature details, a summary and a truncation
flag. Handle these as sensitive data. Catalog validation returns the
compatible Catalog revision and leaves the policy handle unchanged.

Simulation takes a Record and an optional Catalog. Pass the original Catalog
when the Record pins a revision and the policy has no matching Catalog.
Simulation evaluates the candidate using recorded facts, time, limits and
observations. Missing or ambiguous replies stop evaluation without calling
a provider. Verify the original decision separately with baseline replay.

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-22 | Show Catalog replay in each embedded SDK. |
| 2026-12-22 | List detailed recording, Catalog validation and simulation methods. |
| 2026-12-19 | Centralize the Codel Engine reference. |
