<h1 align="center">
  <img src="assets/brand/codel-logo.png" alt="Codel" width="360">
</h1>

<p align="center"><strong>Corint Decision Language</strong></p>

A declarative decision language for risk management, fraud prevention, security, and AI agent governance.

Codel policies define which conditions to check, how to combine risk scores, and
when to approve, decline, or refer a request for review.

The name Codel combines **Co**rint, **De**cision, and **L**anguage. CDL is the
technical abbreviation.

[Get started with a policy](docs/getting-started.md) · [Read the specification](spec/README.md) · [Browse 23 examples](examples/README.md)

## Repository layout

| Directory | Contents |
|---|---|
| [`spec/`](spec/README.md) | Language definitions, version rules and [JSON schemas](spec/0.2/schema/) |
| [`packages/`](packages/README.md) | Rust workspace members and SDK packages for Java, Python, Go and TypeScript |
| [`examples/`](examples/README.md) | Independent policy scenarios with sample facts and expected decisions |
| [`tests/`](tests/README.md) | Scenario tests, SQLite fixtures and controlled provider responses |
| [`docs/`](docs/README.md) | Getting started, domain modeling and development kit architecture |
| [`skills/`](skills/codel-toolkit/SKILL.md) | Agent guidance for the Codel language, SDK and CLI |
| [`assets/`](assets/) | [Brand artwork](assets/brand/) |

## Codel development kit

The [Cargo workspace](Cargo.toml) builds the compiler, engine, Rust SDK
and command-line tool described in the [architecture](docs/architecture.md).
Java, Python, Go and TypeScript share the [native library](packages/codel-ffi/README.md).

| Component | Responsibility |
|---|---|
| **Codel** | Defines the syntax and semantics of each language version. |
| **Codel Compiler** | Validates policies, resolves references and compiles each policy for its declared version. |
| **Codel Engine** | Executes compiled policies and implements every released version's semantics, including external calls and evaluation. |
| **Codel SDK** | Lets developers integrate Codel into their applications through language-specific APIs. Use Rust, Java, Python, Go or TypeScript. |
| **Codel CLI** | Provides a command-line interface to the SDK for policy validation, import resolution, compilation, execution, testing and decision explanations. |

## Releases

The [release runbook](docs/runbooks/releasing.md) covers manual releases from
a tested `main` commit. The [product version](version.json) tracks the CLI and
SDKs. Build zero marks a checkout before its first release.

## Running Codel policies

From the repository root, run a [pricing decision](examples/risk/risk-pricing/)
and compare it with the expected result.

```sh
cargo run --locked -p codel-cli -- test --root examples/risk/risk-pricing
cargo test --workspace --locked
```

The [CLI](packages/codel-cli/README.md) executes local policies with no live
bindings. The [Rust SDK](packages/codel-sdk-rust/README.md) accepts a host
provider. Run the [scenario tests](tests/README.md) with
`cargo test --locked -p codel-tests` to exercise SQLite-backed data and mocked external calls.
Passing the example suite alone does not establish full release conformance.

With the [Codel SDK](docs/architecture.md#codel-sdk), you can compile policies,
register data providers and run decisions directly in your application.
If you want to expose decisions through a service, you have two options.

- **Build your own decision service.** Embed the SDK in your service and
  choose your API, data providers, access controls and deployment process.
- **Use [Corint Decision](https://corint.ai/platform/corint-decision).**
  The managed service provides connectors, policy deployment, access controls
  and auditing.

The *host* is the application or service running the policy. It registers
providers and supplies connections and credentials. Codel can run
independently of Corint Decision.

## Language versions

[Codel 0.2](spec/0.2/overall.md) is the latest released language version.
Declare `codel: "0.2"` once in each [Registry entry file](spec/0.2/registry.md).
All resources in the policy inherit this language version. Track policy
revisions separately. The [version manifest](spec/versions.json) lists
released and draft versions. Unlisted versions, including 0.1, are
deprecated and unsupported.

The Rust packages are still under development. Full 0.2 support requires
the compiler and engine to pass [release conformance](spec/0.2/overall.md#release-conformance),
including all external operations.

The [decision data model](spec/0.2/overall.md#decision-data-model) is
**Facts → Variables → Results**. Read request inputs through `facts.*`,
store intermediate values in `vars.*` and use `results` for call and
decision results. The host tracks ownership, revision history and deployment
status outside the policy. See [execution diagnostics](spec/0.2/errors.md)
for failures and the [engine tracing design](packages/codel-engine/README.md#trace-and-replay) for decision explanations.

## Working with an agent

The [Codel Toolkit skill](skills/codel-toolkit/SKILL.md) helps an agent
explain the language, [write and review policies](skills/codel-toolkit/references/policy-authoring.md),
[integrate the SDK](skills/codel-toolkit/references/sdk.md) and
[use the CLI](skills/codel-toolkit/references/cli.md). It checks which
interfaces are available in the target project.

## Policy files

Follow the [developer tutorial](docs/guides/policy-authoring.md) to change
a threshold and add a pricing tier.

Use `.yaml` for new policies, examples, and test fixtures. Codel also accepts
`.cdl` and `.yml`. All three follow the [same YAML rules](spec/0.2/overall.md#yaml-source)
and can appear in one policy set. Imports must match the actual filenames.

Keep policy resources under a policy root such as [examples/fraud/payment](examples/fraud/payment/).
Keep system settings in a separate `config/` directory using `.yaml`.
GitHub and VS Code use the repository's YAML highlighting settings for `.cdl`.
For standalone files, select YAML mode if your editor opens them as plain text.

## Specification and examples

- [Codel 0.2](spec/0.2/overall.md) for the version contract, examples and acceptance cases.
- [Decision language](spec/0.2/overall.md#resource-roles) for Registry, Pipeline, Ruleset, Rule and their [expressions](spec/0.2/expression.md)
- [Data model](spec/0.2/context.md) for immutable facts, shared variables and call results
- [External capabilities](spec/0.2/overall.md#external-capabilities) for [Feature](spec/0.2/feature.md), [List](spec/0.2/list.md), [Service](spec/0.2/service.md), [Model](spec/0.2/model.md), [State](spec/0.2/state.md), [Graph](spec/0.2/graph.md) and [Content](spec/0.2/content.md)
- [Import and resource resolution](spec/0.2/import.md)
- [Source validation schema](spec/0.2/schema/authoring.json) and [normalized decision resources](spec/0.2/schema/language.json)
- [Payment fraud screening walkthrough](examples/fraud/payment/guide.md)

The [knowledge ingestion example](examples/agent-governance/knowledge-ingestion/registry.yaml)
checks a document and its author's network, requests a prediction when
needed and updates a persistent counter. A host can also supply a prepared
prediction as a fact, as in [transfer verification](examples/fraud/transfer-verification/registry.yaml).

### Policy examples

The [domain modeling guide](docs/domain-modeling.md) uses existing
policies to explain authorization, delegation, obligations, constraints,
evidence and data provenance. It shows how to divide the work between a
policy and its host.

Browse the [scenario catalog](examples/README.md) by area. Each scenario
has its own Registry, import root, input contract, sample request and expected result.

- [Risk management](examples/README.md#risk-management)
- [Fraud prevention](examples/README.md#fraud-prevention)
- [Security](examples/README.md#security)
- [Agent governance](examples/README.md#agent-governance)

## License

Codel is licensed under the [Apache License, Version 2.0](LICENSE)
(`Apache-2.0`). This includes the language specification, schemas and examples
in this repository. Corint Decision is a separate product with its own terms.
