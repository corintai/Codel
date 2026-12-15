# Codel development kit architecture

## Background

The [specification](../spec/README.md) defines the language. The
[Rust packages](../packages/README.md) implement the compiler, evaluation,
replay, embedded API and command-line tool. The design also describes release
requirements and language bindings. The project
uses the [Apache License, Version 2.0](../LICENSE).

## Goals

Applications should be able to embed Codel, build a decision service or
access one over the network. All entry points should agree on decisions
and diagnostics for the same policy, facts and provider responses.

## Scope

| Component | Responsibility |
|---|---|
| **Codel** | Defines versioned syntax, semantics and conformance cases. |
| **Codel Compiler** | Parses sources, resolves imports, checks types and control flow, and compiles policies. |
| **Codel Engine** | Executes compiled policies and implements all semantics of each released version, including external calls and failures. |
| **[Codel Runtime](../packages/codel-runtime/README.md)** | Implements the standard Provider, resolves trusted bindings, runs connectors and verifies data freshness. |
| **Codel SDK** | Lets developers integrate Codel into their applications through language-specific APIs. Use Rust, Java, Python, Go or TypeScript. |
| **Codel CLI** | Provides a command-line interface to the SDK for policy validation, import resolution, compilation, execution, testing and decision explanations. |

## Proposal

The [Cargo workspace](../Cargo.toml) includes the C ABI and a separate scenario test package.
`codel-lang` supplies the syntax tree and shared types to `codel-compiler`
and `codel-engine`. The Rust SDK coordinates compilation and execution.
The CLI and the other language SDKs call that same Rust API.

### Deployment options

An application can run policies in-process through the SDK. For a network
API, you can build your own decision service with the SDK or use
[Corint Decision](https://corint.ai/platform/corint-decision). Both services
sit outside the Codel development kit.

```mermaid
flowchart TB
    Client[Service client] -->|API| Custom[Your decision service]
    Client -->|API| Corint[Corint Decision]
    App[Application] --> Bindings
    RustApp[Rust application] --> SDK
    Custom --> SDK
    Corint --> SDK
    subgraph Codel[Codel development kit]
        Bindings[Java, Python, Go or TypeScript SDK] --> FFI[C ABI] --> SDK[Rust SDK]
        CLI[Codel CLI] --> SDK
        SDK --> Compiler[Codel Compiler]
        SDK --> Engine[Codel Engine]
        Compiler --> Lang[codel-lang]
        Engine --> Lang
        Engine --> Providers[Provider interfaces]
        Runtime[Codel Runtime] -. implements .-> Providers
        Runtime --> Drivers[SQL, Redis and HTTP connectors]
        Runtime --> Inference[HTTP model client or local worker]
        SDK --> Runtime
    end
    Connectors[Host-provided connectors] -. implement .-> Providers
```

Building, testing and using the SDK must work without a private checkout,
service account or running decision service.

## Codel SDK

The SDK is the primary integration point for application developers.
The SDK supports Rust, Java, Python, Go and TypeScript. Each API should
follow its language's conventions for types, errors and provider registration
while preserving the same Codel behavior. The [Rust SDK](../packages/codel-sdk-rust/)
uses the crate name `codel`. When an application loads policy source,
the SDK validates the source, resolves imports and compiles the policy.
Only successfully compiled policies reach the engine.

| Operation | What the caller supplies | What the SDK returns |
|---|---|---|
| Validate and resolve | Policy sources, an import root and any input schema | Diagnostics with source locations and a resolved resource graph when available |
| Compile | A complete policy and its input contract | A reusable compiled policy or compilation diagnostics |
| Configure | A compiled policy and application-provided bindings | An engine ready to evaluate requests |
| Execute | Request facts and context | The decision defined by the language version, or a structured error |
| Test | A policy, sample requests, controlled providers and expected outcomes | Per-case results and differences from the expected decisions |
| Explain and replay | A trace or the policy, input and recorded provider observations | A decision explanation or a reproduced evaluation |

The SDK delegates language checks to the compiler and evaluation to the engine.
The Registry's `codel` declaration selects the language for the whole
policy. Resolve all resources under that selection, including shared
dependencies. A complete policy without that declaration fails. Only
isolated resource checks may select a version through the SDK or CLI,
defaulting to `latest_supported`. Keep SDK and policy revisions separate.
Use the same [language diagnostics](../spec/0.1/errors.md) across bindings.
Preserve the operation with each code. Replay failures use the engine's
separate `E_REPLAY` diagnostic.
The host supplies one [evaluation time](../spec/0.1/feature.md#evaluation-time)
per request. The engine owns [trace recording and replay](../packages/codel-engine/README.md#trace-and-replay).
The SDK exposes tracing controls and replay to applications and the CLI.
Replay uses the recorded time and observations without repeating external effects.

The [Codel CLI](../packages/codel-cli/) will expose validation, resolution,
compilation, execution, testing and explanation through this API.

## Resumable evaluation

Inline and host-driven requests use the same evaluator. The Rust core
suspends only at a provider boundary. The host owns I/O, timers and
scheduling. A continuation holds the request's evaluation state, local
results, budgets and staged writes. Resuming consumes it exactly once.
Drop a continuation to cancel future work. Reconcile any dispatched
commit whose outcome is unknown before retrying.

Independent read-only requests may be grouped by the Rust SDK. Each
contributes a call or a [parallel group](../spec/0.1/pipeline.md#25-parallel-reads)
per round. Correlate replies by request order and then by member order. A single request follows Codel short circuits and control
flow, with no speculative calls. [Recorded comparisons](../packages/codel-cli/README.md#compare-historical-records-offline)
run against a closed set of observations, without accessing a live connector.

## Providers and production services

The standard runtime can execute all seven resource types in an embedded
application. The host chooses trusted configuration and can register custom
providers for additional sources. The CLI and native SDK bindings share the
Rust runtime. The Rust SDK also supports a driver-free build. A policy using only request facts can run locally without a
network service. A policy that uses external data needs bindings for the
operations it invokes.

Compile from declarations alone. A host binding cannot supply an
undeclared List or change a declared matching mode. Keep endpoints,
credentials, backend configuration and physical data paths in the host.
Normalize business units across requests and provider responses. Bindings
must implement the specified aggregation and null behavior.

For example, an embedded application can supply an in-memory blocklist while
a decision service binds the same List to a database. Codel Engine decides when
to query it, applies negation only to a successful result and propagates
lookup failures according to the [List contract](../spec/0.1/list.md). The standard runtime can perform the lookup from an inline array,
a file, a versioned SQL snapshot or an HTTP Provider. A skipped branch makes no request.

For a published [HTTP model](../packages/codel-runtime/README.md#http-model-service),
the runtime verifies the configured tenant and model identity at activation.
Under a read-only batch it groups predictions by binding after the engine
reaches them. It checks the returned inputs' digest, invocation ID and model
identity before exposing scores. The independent model service owns
publication, artifacts and inference. A local model binding still supports
embedded deployment.

When you build your own service, you control connector credentials, policy
deployment and rollback, authentication, tenant isolation, request limits
and audit storage. Corint Decision manages these functions for its users.
In every deployment, the host decides how to act on returned intents.
The engine never performs those actions on its own.

### Execution limits

The frontend enforces source limits independently of parser stack layout.
The engine owns VM budgets, cache capacities and memory management.
Keep operational limits explicit in configuration and record them with
replay inputs. A host budget failure stops the request with
`E_EXECUTION_LIMIT`. Never reject a language-valid expression solely
because an optimization changed its compiled instruction count.

## Impact

A change to the language starts in [`spec/`](../spec/README.md). Update the
affected package implementations, examples and package tests together.
Keep tests close to the code they exercise. For example, compiler tests
cover illegal score references, while engine tests cover score accumulation
and overflow.

## Verification

1. Build and test Codel independently. Run the [version-specific conformance
   suite](../spec/0.1/overall.md#release-conformance) with controlled providers.
2. Run the same policy, input and provider responses through each available
   SDK language binding and the CLI. Compare decisions, errors, action
   intents and provider calls.
3. Each service can repeat the cases through its own API and verify that
   its integration preserves the same language behavior.

Codel release conformance is independent of service integration tests.

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-15 | Document HTTP model activation and batched inference. |
| 2026-12-15 | Describe the embedded runtime, scoped connectors and model execution. |
| 2026-12-15 | Align the language references with Codel 0.1. |
| 2026-12-14 | Add the shared ABI and language bindings. |
| 2026-12-14 | Document the standalone Rust implementation and SDK integration. |
| 2026-12-14 | Separate host binding configuration, execution budgets and replay diagnostics from language rules. |
| 2026-12-14 | Define Registry-based language selection and inheritance. |
| 2026-12-14 | Specify the SDK evaluation time, replay inputs and shared diagnostics. |
| 2026-12-14 | Map the compiler, engine, CLI and language SDKs to the shared package layout. |
