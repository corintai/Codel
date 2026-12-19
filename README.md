<h1 align="center">
  <img src="assets/brand/codel-logo.png" alt="Codel" width="360">
</h1>

<p align="center">Corint Decision Language</p>
<p align="center"><strong>AI-Written Policies. Deterministic Decisions.</strong></p>

Codel is an open-source decision language and Rust engine for risk management,
fraud prevention, security and AI agent governance. Write a YAML policy that
defines what data to fetch, how to evaluate it and what action to request.
Run it from the command line or embed it in your application.

[Install the CLI](#install-the-cli) · [Use the SDKs](#use-the-sdks) · [Explore four business domains](docs/examples.md) · [Read the specification](spec/README.md) · [See benchmarks](#performance)

## Why Codel?

- **Designed for AI agents.** Agents can use the
  [language specification](spec/0.1/overall.md), [schemas](spec/0.1/schema/authoring.json)
  and [Codel Toolkit skill](skills/codel-toolkit/SKILL.md) to draft policies,
  update rules and test boundary cases.
- **Human-readable YAML.** Reviewers can follow a decision from its conditions
  to its outcome in the same YAML the engine runs.
- **One policy from data to action.** A policy can [compute features across
  data sources](#external-capabilities-and-data-sources), call services and
  models when needed, and request follow-up actions. Your application
  doesn't have to precompute every input.
- **Rust performance.** Compile once and share the policy across workers.
  With 100 simple rules, the [Apple M4 benchmark](#performance) measured
  11.83 µs median latency on one thread and 312,372 evaluations per second
  on four threads.
- **Deterministic execution.** The engine needs no LLM. Given the same policy
  revision, request, evaluation time and provider responses, it returns the
  same decision.
- **Policy as code.** Commit policies and tests together in Git, review the
  diff in a pull request and roll back by reverting the commit.

### What a policy change looks like

This [credit scoring rule](examples/policies/risk/rules/high-utilization.yaml)
adds 35 points when a customer uses at least 80% of their revolving credit.

```yaml
rule:
  id: high_utilization
  name: "At least eighty percent of revolving credit used"
  when: facts.utilization_bps >= 8000
  score: 35
```

In the [sample request](examples/test/risk/credit-scoring/request.json), two late
payments add another 45 points. The [ruleset](examples/policies/risk/rulesets/repayment-risk.yaml)
totals 80 points and the policy declines. At 79.99% utilization, the same
customer scores 45 and goes to review.

Give an agent the [authoring guide](skills/codel-toolkit/references/policy-authoring.md) and a task like this.

> Raise the utilization threshold to 85%. Update the rule name and add cases
> at 84.99% and 85%. Keep the other rules unchanged. Show the decision diff
> for the original request and explain which rule changed the outcome.

## Business scenarios

The [four domain policies](docs/examples.md#domain-policies) route 42 operations.
Each domain has its own [language examples](docs/examples.md#find-a-language-example),
including [all four Action combinations](docs/examples.md#action-combinations-by-domain). Run 104 local cases with
`python3 -B examples/test/run.py test`. Eight additional cases use external databases.

| Area | Decisions you can model |
|---|---|
| Risk management | Determine [credit eligibility](examples/policies/risk/pipelines/credit-admission.yaml), set limits, [price a loan](docs/getting-started.md) and manage overdue accounts. |
| Fraud prevention | Detect account takeovers, [screen payments](docs/guides/payment.md), verify transfers and identify linked fraud rings. |
| Security | Check resource access, require independent approval for privileged operations and [limit data exports](examples/policies/security/pipelines/data-export.yaml). |
| AI agent governance | Authorize [tool calls](examples/policies/agent-governance/pipelines/tool-call.yaml), enforce spending and delegation limits, and screen content for prompt injection. |

## Install the CLI

Codel provides prebuilt binaries for macOS and Linux (glibc) on x64 and ARM64.
No Rust toolchain is required.

### Download a release

Download the archive for your machine and `SHA256SUMS` from
[GitHub Releases](https://github.com/corintai/Codel/releases/latest).
Choose `darwin-arm64` for Apple Silicon, `darwin-x64` for Intel Macs,
`linux-arm64` for 64-bit ARM Linux or `linux-x64` for x86-64 Linux.

Run these commands from the download directory. Replace the Apple Silicon
filename with the one you downloaded. On Linux, use `sha256sum -c -` in
place of `shasum -a 256 -c -`.

```sh
archive=codel-cli-0.1.0-darwin-arm64.tar.gz
grep -F "  $archive" SHA256SUMS | shasum -a 256 -c - &&
  tar -xzf "$archive" &&
  mkdir -p "$HOME/.local/bin" &&
  install -m 755 "${archive%.tar.gz}/codel" "$HOME/.local/bin/codel"
export PATH="$HOME/.local/bin:$PATH"
codel --version
```

Add `~/.local/bin` to your shell profile to keep `codel` on your PATH.

### One-line installers

Homebrew installs the latest release from the [Corint tap](https://github.com/corintai/homebrew-tap).
You can also run
`bash scripts/install.sh` from a checkout containing the [installer](scripts/install.sh).

| Method | Command |
|---|---|
| curl | `curl -fsSL https://corint.ai/codel/install \| bash` |
| Homebrew | `brew install corintai/tap/codel` |
| npm (Node.js 18+) | `npm install -g @corint/codel-cli` |

The Bash installer checks SHA-256 and defaults to `~/.local/bin`. Keep npm
optional dependencies enabled to install the correct executable.

### Upgrade the CLI

```sh
codel upgrade --check             # Check for a newer version
codel upgrade                     # Confirm and install the update
codel upgrade --check --changelog # Read the release notes without installing
codel upgrade --check --json      # Check from a script
```

Background update checks are off by default. Set `CODEL_UPDATE_CHECK=1`
to enable reminders. Only an explicit upgrade command can install a release.

If you use the original 0.1.0 binary, update once through your
[original installation method](packages/codel-cli/README.md#installation)
to get the `upgrade` command.

Standalone installations verify the download and keep one backup for
`codel upgrade --rollback`. Homebrew and global npm installations use their
package manager. This checkout also supports rebuilding Cargo installations
from the selected release tag. See the [CLI guide](packages/codel-cli/README.md#upgrade)
for version selection, unattended upgrades and update reminders.

## Run your first decision

Run `codel --help` to list commands. In this checkout, running `codel`
alone also shows the list. Use `codel test --help` to see the test options.

From a directory where `demo` does not yet exist, create a working policy and
test it against the generated request and expected result.

```sh
codel init --policy demo
codel test --policy demo
codel explain --policy demo --facts request.json
```

Use `--policy` (`-p`) to select one directory containing a Registry. The default
is the current directory. Relative `--facts` (`-f`) paths start in that directory.
For example, `codel execute -p demo -f request.json` and
`(cd demo && codel execute)` run the same request.

Open `demo/registry.yaml`. The first branch sends amounts of 100 or more to
review. The default branch approves smaller amounts. Change the amount in
`demo/request.json` to 99 and run `codel execute --policy demo --facts request.json`
to see the decision change. The test now fails because `demo/expected.json` still expects review.

The Registry declares `codel: "0.1"` once for all imported files in this
checkout. The [language version](spec/versions.json) and the CLI and SDK
[release version](version.json) are tracked separately. The published
[v0.1.0 binaries](https://github.com/corintai/Codel/releases/tag/v0.1.0)
use the earlier `codel: "0.2"` declaration. To run examples from this
checkout, [build the CLI from source](packages/codel-cli/README.md#build-from-source).

## Use the SDKs

Use `Policy` for a fixed version. For a long-running application, open an
[`Engine`](docs/architecture.md#snapshots-and-hot-reload) once. Choose
`watch` for local filesystem notifications, `poll` for periodic digest checks
or `manual` (the default) for explicit publication. All five SDKs reuse
unchanged compiled policies and keep the previous snapshot on failure.

Run these examples from the directory **containing** `demo/`. Each loads
the policy once and evaluates two requests. The second argument is the
evaluation timestamp in Unix seconds. Expect approval for 99 and review
for 100.

### Python

Install with `python3 -m pip install corint-codel` in a virtual environment.

```python
from corint_codel import Policy

with Policy("demo") as policy:
    for amount in (99, 100):
        result = policy.execute({"amount": amount}, 1767225600)
        print(amount, result["outcome"])
```

<details>
<summary><strong>TypeScript / Node.js</strong></summary>

Install the SDK with `npm install @corint/codel`. The example also runs as
plain JavaScript in a Node.js ES module.

```typescript
import { Policy } from "@corint/codel"

const policy = new Policy("demo")
try {
  for (const amount of [99, 100]) {
    const result = await policy.executeAsync({ amount }, 1767225600)
    console.log(amount, result.outcome)
  }
} finally {
  policy.close()
}
```

</details>

<details>
<summary><strong>Rust</strong></summary>

In a Cargo project, run `cargo add codel serde_json`. Save this as
`src/main.rs` and run `cargo run`.

```rust
use codel::{Policy, Unbound};
use serde_json::json;
use std::path::Path;

fn main() -> codel::Result<()> {
    let policy = Policy::load(Path::new("demo"), "registry.yaml", "input-schema.yaml")?;
    for amount in [99, 100] {
        let result = policy.execute(json!({"amount": amount}), 1767225600, &Unbound)?;
        println!("{amount} {}", result["outcome"]);
    }
    Ok(())
}
```

</details>

See the [Python](packages/codel-sdk-python/README.md),
[TypeScript](packages/codel-sdk-typescript/README.md) and
[Rust](packages/codel-sdk-rust/README.md) guides for providers, batch execution
and async calls. [Java](packages/codel-sdk-java/README.md) and
[Go](packages/codel-sdk-go/README.md) bindings are available as source.

## Running Codel policies

The [data model](spec/0.1/context.md) follows **Facts → Variables → Results**.
A policy reads request data through `facts`, stores intermediate values in
`vars` and uses `results` to make a decision. A ruleset can aggregate scores
or stop at the first veto. A [decision table](spec/0.1/table.md) selects
the first matching row. Use [parallel reads](spec/0.1/pipeline.md#25-parallel-reads)
to gather independent Service results before evaluating a table.
The pipeline selects the final outcome, reasons, output values and
[typed Actions](spec/0.1/action.md). By default the caller receives the
intents. To send them through HTTP, Kafka or RabbitMQ, configure
[Action delivery and recovery](docs/domains/actions/design.md).

### External capabilities and data sources

The [login policy](examples/policies/fraud/pipelines/login.yaml) checks a
blocklist before querying account relationships. Its [feature definitions](examples/policies/fraud/features/login.yaml)
count failed logins over the past hour and compute account age from a separate
data source. You can change the time window in YAML without changing the
request your application sends.

The [transfer policy](examples/policies/fraud/pipelines/transfer-verification.yaml)
calls an identity service only when the model's fraud probability falls
in the range `0.80 ≤ p < 0.95`. The same policy specifies when to request
manual review.

Codel provides six [resource kinds](docs/guides/policy-authoring.md#choosing-a-resource)
for gathering and updating data. Actions describe what should happen after
the decision.

| Capability | Example use |
|---|---|
| [Feature](spec/0.1/feature.md) | Count payments over a time window or look up a customer's risk tier. |
| [List](spec/0.1/list.md) | Check whether a device appears on a watchlist. |
| [Service](spec/0.1/service.md) | Verify identity or inspect text and validate typed response fields. |
| [Model](spec/0.1/model.md) | Request a fraud probability and apply policy thresholds. |
| [Graph](spec/0.1/graph.md) | Count connections between an applicant and known fraudulent accounts. |
| [State](spec/0.1/state.md) | Track repeated violations across requests and detect conflicting updates. |
| [Action](spec/0.1/action.md) | Request a login challenge or send a transfer to manual review. |

The [standard runtime](packages/codel-runtime/README.md) reads trusted
[Resource Bindings](docs/architecture.md#resource-bindings) to connect policies
to data sources and services.
Each [provider](packages/codel-runtime/README.md#named-providers) publishes logical assets.
Use `from` on external declarations and `to` on Actions intended for delivery.
An expression Feature runs locally. An Action without `to` returns an intent only.
Keep connection settings in a [runtime home](packages/codel-cli/README.md#runtime-home-and-resource-catalog)
or load Resource Bindings from an application database. Live CLI evaluation
uses `~/.corint/codel/bindings.yaml` by default. Migrate [policy declarations and Resource Bindings](packages/codel-runtime/README.md#binding-contract) together. Share the generated
[Resource Catalog](docs/architecture.md#resource-catalog) with policy authors.
Rust hosts can authorize a database row with `Repository::from_bindings_with`
or register [custom providers](packages/codel-sdk-rust/README.md#providing-data).

Use the [RisingWave walkthrough](packages/codel-runtime/README.md#query-a-risingwave-materialized-view)
to query a versioned materialized view from the CLI or SDK, verify the source
watermark, and replay a decision offline. SQL bindings also support PostgreSQL,
SQLite, MySQL and ClickHouse. Redis supports current lookups of scalars, hash members and top-level JSON fields.

See the [knowledge ingestion policy](examples/policies/agent-governance/pipelines/ingest.yaml)
for a decision that combines a scanning Service, Graph, Model and State. You can embed
the SDK, build your own decision service or use
[Corint Decision](https://corint.ai/platform/corint-decision).

## Performance

The Rust engine evaluates a compiled policy in process. The following results
are medians of three runs of the [v0.1.0 benchmark](https://github.com/corintai/Codel/blob/v0.1.0/tests/benches/engine.rs)
on an Apple M4 (10 CPU cores, 16 GB RAM), macOS 26.7.3, Rust 1.97.1.

| Threshold rules | p50 latency | p95 latency | p99 latency | Evaluations/s, 4 workers |
|---:|---:|---:|---:|---:|
| 1 | 0.75 µs | 0.79 µs | 0.83 µs | 3,110,037 |
| 100 | 11.83 µs | 12.04 µs | 14.96 µs | 312,372 |
| 1,000 | 146.75 µs | 156.29 µs | 169.79 µs | 25,435 |

Each request evaluates every rule against one numeric fact. Latency was
measured on one thread after warm-up. Throughput was measured separately
with four threads sharing the compiled policy. Each run sampled 10,000,
1,000 and 100 requests respectively for the three latency rows. The table
excludes compilation, tracing, HTTP and external calls.

- **Recording and replay data.** Enabling trace recording for 100 rules
  raised p50 latency to 83.5 µs and yielded 42,412 evaluations/s.
- **Larger workloads.** One iteration across four independent 2,500-rule
  policies took 1.72 ms at p50 with recording off. Four workers completed
  2,265 such iterations/s.

Run the [benchmark](tests/README.md#engine-benchmark) from the repository root.
Use the `v0.1.0` tag to reproduce the workload above.

```sh
cargo bench --locked -p codel-tests --bench engine
```

## Learn more

- [Write and modify a policy](docs/guides/policy-authoring.md) · [Model business decisions](docs/domain-modeling.md)
- [Codel 0.1 specification](spec/0.1/overall.md) · [Expressions](spec/0.1/expression.md) · [Diagnostics](spec/0.1/errors.md)
- [Architecture](docs/architecture.md) · [Trace and replay](packages/codel-engine/README.md#trace-and-replay) · [Release guide](docs/runbooks/releasing.md)

## License

Codel is licensed under the [Apache License, Version 2.0](LICENSE), including
the language specification, schemas and examples. Corint Decision is a
separate product with its own terms.
