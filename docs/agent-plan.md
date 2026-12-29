# Codel for agents

Final plan incorporating Reviewer feedback. Baseline `c113006`, language 0.1, Catalog v12.
See the [tool contracts](cli/agent-tools.md) and [language rule index](../spec/0.1/rules.md).

Cognition supplies business semantics, objectives, candidates and independent
expectations. Codel compiles, executes and produces evidence. The host owns
authorization, credentials, review and publication. A nullable value needs a
business choice. No migration tool may invent that choice or rank policies.

## 1. Make checks trustworthy

- Reject duplicate raw JSON and YAML keys before decoding. Hosts must do
  this before passing maps. Close fixture and decision formats. Check
  assertion coverage and support individual occurrences of a call.
- Compare public decisions, State, ordered calls, Action parameters and
  declared destinations separately. Use strict lint and effect gates for
  agent work. Keep ordinary outcome feedback gates compatible.
- Report nullable reads with source positions and guards, including formulas,
  disabled Features and empty windows. Retain hard errors for unsafe external
  result access. Preserve existing Service failure behavior.
- Pin offline Catalog, source revision, input contract and evaluation time.
  Disable implicit resource discovery in offline mode. Preserve historical Record replay.
- Keep historical release fixtures, retire language 0.2 and preserve explicit
  expression declarations with migration warnings. Use a fresh identifier
  such as 0.3 for a future incompatible release.

**Exit checks.** Reject duplicate keys and misspelled or unused assertions.
Exercise the unguarded inference budget with positive COUNT and null SUM,
then its guarded HOLD path. Compare test, execute and explain on the same
snapshot. Reject a conflicting timestamp and a lost destination even when
the outcome stays the same. A logical destination cannot prove delivery.

## 2. Understand and edit a policy

- Publish versioned capabilities, embedded schemas, topic lookup and stable
  rule IDs. Show source locations, types, possible consumers and unresolved
  bindings. Classify Catalog compatibility and event time changes.
- Preview scoped edits against an exact revision. Support optional file
  digests, scoped formatting and comparison with an independently supplied
  candidate. Protect fixtures, expectations and provider configuration.
- Freeze the [24-task benchmark](runbooks/agent-benchmark.md) separately
  from candidate submissions. Distinguish reference runs from model trials.

**Exit checks.** Trace a grouped Feature to its source and Registry consumers.
Reject stale edits, unrelated changes and altered test inputs. Verify unchanged
source bytes after preview. Grade reference submissions and negative controls.

## 3. Verify behavior

- Check caller-defined assertions over bounded domains, report coverage and
  counterexamples, and evaluate candidates on identical input evidence.
  No evidence, zero comparable cases and unreached assertions cannot pass.
- Implement [continuous State cases S1–S6](domains/backtesting/roadmap.md).
  Start each side from explicit isolated state. Missing or ambiguous evidence
  blocks **all** subsequent rows on that side. Continue the other side.
  A local store failure or uncertain commit aborts the run.
- Label assumed order as `assumed_scenario`. Report comparable and excluded
  counts. No production State writes, network fallback or delivery.

**Exit checks.** Exercise both sides of a threshold, vacuous guards, missing
replies and a changed candidate. Run verification benchmark tasks and S1–S6,
including cross-user blocking and independent commits.

## 4. Scale execution and integrate

- Share compatible physical scans only after demand within an evaluation.
  Preserve lazy reads, exact engine arithmetic, logical call budgets and replay.
- Bound daemon startup, connect, writes and reads. Expose queue and timeout
  counters. Never retry a sent request automatically.
- Share Rust contracts with the CLI and publish the [SDK matrix](sdk/ffi.md).
  Offer scoped read-only MCP tools and LSP diagnostics, completion, hover and
  navigation. Keep raw records, private reasons, routes, keys and credentials
  inside the trusted host.

**Exit checks.** Compare actual SQLite reads with logical observations and
replay, including incompatible windows and cache limits. Exercise daemon
contention and lost replies. Run SDK binding contracts, framed stdio tests,
the Rust workspace suite and documentation checks with an isolated spec copy.
