# Using the Codel SDK

## Identify the application binding

Inspect the application's dependencies, lockfile, existing integration and
tests. Check the binding's actual exports and supported Codel versions.
The [SDK design](../../../docs/architecture.md#codel-sdk) describes intended
operations. Check the relevant package before proposing executable code.

| Application | Package reference | Integration check |
|---|---|---|
| Rust | [Rust SDK](../../../packages/codel-sdk-rust/README.md) | Use the public `codel` crate. Load a Registry with `Policy::load` or use `Policy::from_sources` for in-memory files. Keep compiler and engine internals behind the SDK. |
| Java | [Java SDK](../../../packages/codel-sdk-java/README.md) | Preserve structured compilation diagnostics at the JVM boundary. |
| Python | [Python SDK](../../../packages/codel-sdk-python/README.md) | Preserve absent optional inputs separately from explicit nulls. |
| Go | [Go SDK](../../../packages/codel-sdk-go/README.md) | Compile with cgo and release policy handles with Close. |
| TypeScript | [TypeScript SDK](../../../packages/codel-sdk-typescript/README.md) | Keep required outcomes distinct from optional response fields. |

If a binding is planned or only a scaffold, describe the integration with
verified contracts or clearly labeled pseudocode. Avoid invented installation
commands, imports, method names and dependency versions.

## Integrate a policy

1. Load the Registry entry with its policy import root and the separate
   request schema. Use its `codel` string for all dependencies. Never
   substitute an SDK default for a missing Registry declaration.
   Handle validation, resolution and compilation diagnostics
   before serving requests. Use the SDK's loader when it combines these stages.
2. Reuse the compiled policy for the same source and input contract. Register
   the providers required by the policy using host configuration. Supply
   endpoints, credentials and storage there. Every List still needs a
   declaration. Normalize business units before sending data to Codel. Keep request
   values and intermediate variables isolated across calls.
3. Pass the request shape declared by the selected version. Preserve numeric
   precision, units, array element types and absent fields across the binding.
   Supply one [evaluation instant](../../../spec/0.1/feature.md#evaluation-time)
   for the request, including child calls.
4. Handle [evaluation errors](../../../spec/0.1/errors.md) separately from business outcomes. Return only
   permitted fields and reasons to the caller. The application decides how to
   act on intents. Check State commit semantics before retrying a request.

## Check the integration

Use the application's test harness with controlled providers. Compare a
normal case, a boundary case and a relevant failure. Verify the decision
and observable effects, including which calls were skipped. For replay,
use the recorded time and observations, including State commit outcomes,
without live calls or persistent writes. Preserve engine replay errors
separately from language diagnostics.

For a discrepancy across bindings or with the [CLI](cli.md), first compare
the policy revision, entry, language version, input schema, serialized facts,
provider observations and evaluation time. Identify the earliest stage where
they differ. A successful package build alone says nothing about the policy.

Use the original serialized record for cross-language replay. In Node.js,
persist `record.raw` and pass the original string to `replay`. Parsing the
record as a JavaScript object can change the numeric tokens. Batch execution
stops on the first error and preserves all preceding State commits. The evaluation
error message starts with the zero-based request index, such as `batch[1]`. Wait for
asynchronous calls before closing handles.

For asynchronous host I/O use the [resumable SDK](../../../packages/codel-sdk-rust/README.md#host-driven-execution).
Each continuation is single use. For explicit parallel reads dispatch the pending call plus `siblings()` and submit all replies via `resume_batch`. Preserve input order for batched replies
and never dispatch an unreached branch. Treat a timed-out State commit
as unknown until reconciled.
