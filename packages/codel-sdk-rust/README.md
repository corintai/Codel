# Codel Rust SDK

Use the `codel` package in this directory or install a published version with
`cargo add codel`. The SDK embeds the product metadata in `codel::VERSION_JSON`. The [architecture](../../docs/architecture.md)
describes the host boundary. Load once and share the immutable policy across requests.

```rust
use codel::{Policy, Unbound};
use std::path::Path;

fn price() -> codel::Result<codel::Value> {
    let policy = Policy::load(Path::new("examples/risk/risk-pricing"),
                              "registry.yaml", "input-schema.yaml")?;
    let facts = serde_json::json!({"operation":"credit.quote","grade":"B","term_months":24});
    policy.execute(facts, 1767225600, &Unbound)
}
```

`validate` checks one source. `resolve` reads the Registry closure. `check_sources`
can check editor files in memory and compile a Registry with an input contract.
Check the returned `linked` flag and `policy` separately. `Policy::from_sources`
accepts a closed map of source labels and text. Missing imports fail without a
filesystem fallback. `Policy::revision` identifies the source and contract bytes.

## Providing data

Pass a synchronous `Provider` or a thread-safe closure to `execute` or `record`.
The host resolves `Call.binding` within its own permissions. Use a blocking worker
when integrating with an async service. The caller supplies UTC Unix seconds.
See [the scenario providers](tests/scenarios.rs) for complete examples.

| Call kind | Successful response |
|---|---|
| `feature` | Array of source rows for the declared feature |
| `lookup` | Object with `found` and the selected `value` when found |
| `list` | Collection of entries or an authoritative Boolean match |
| `service` | HTTP `status` and a decoded JSON `body` when available |
| `model` | Object with the declared output fields |
| `graph`, `content` | `complete` and, on complete coverage, `count` or `matched` |
| `state` | `found`, plus `value` and an opaque `revision` for an existing record |
| `commit` | Return `{"committed":true}` only after checking all observed baselines and applying the batch. Return an error on conflict or uncertainty. |

The host owns data access, credentials and persistence. A decision returns
action intents. The host chooses whether to act on them. SDK results include
internal reasons and must be filtered before public display.

For in-memory collections, construct a `StaticList` once. Pass the declaration’s
matching mode and the query key to `matches`. Record the resulting Boolean.
Providers must honor `Call.as_of` and report `E_AS_OF_UNAVAILABLE` when they
cannot reproduce historical visibility.

## Replay

`Policy::record` captures facts, evaluation time, ordered provider interactions,
the execution trace and the decision or error. Protect the entire record as
sensitive data. `Policy::replay` requires the same revision, uses recorded responses
and never invokes a live provider. An inconsistent replay yields `E_REPLAY`.
Authenticate stored records separately if tamper resistance is required.

Use `Policy::record_with` to set `ExecutionLimits` and disable trace events while
retaining the observations needed for replay. Defaults allow 1,000,000 expression
node evaluations and 1,024 provider calls per request. Replay uses the same budgets.

Use `execute_batch(requests, as_of, provider)` to run a vector in order.
Each evaluation commits independently. A failed evaluation prefixes its
diagnostic message with the zero-based request index, such as `batch[1]`.
A failure ends the batch and preserves earlier commits. Enable the optional `tokio` feature for
`execute_async(facts, as_of, Arc::new(provider)).await`. It runs the engine
on the current Tokio blocking pool. Bound concurrent calls in the host.
`requirements()` exposes referenced resources by kind and ID. A true flag
indicates a State writer.
