<h1 align="center">
  <img src="assets/brand/codel-logo.png" alt="Codel" width="360">
</h1>

<p align="center">Corint Decision Language</p>
<p align="center"><strong>AI-Written Policies. Deterministic Decisions.</strong></p>

Codel is an open-source decision language and Rust engine. People and AI
agents write YAML policies that specify what data to fetch, which rules
to apply and what action to request. Run the same policy in the CLI and
your application to decide whether to approve a loan, challenge a login
or let an agent spend a budget.

[Install](#install-the-cli) · [First decision](#run-your-first-decision) · [Interactive examples](#try-codel-in-your-terminal) · [Plugins](#edit-drools-rules-with-codel) · [Documentation](docs/README.md) · [Specification](spec/README.md) · [简体中文](docs/guides/quickstart-zh.md)

## Why Codel?

1. **AI-native.** Codel is designed for LLMs. AI agents use the
   [language specification](spec/0.1/overall.md), [schemas](spec/0.1/schema/authoring.json)
   and [toolkit](skills/codel-toolkit/SKILL.md) to generate, edit and test policies.

2. **Readable YAML.** You can follow complex business rules directly in the
   policy. In this [transfer policy](examples/policies/fraud/pipelines/transfer-verification.yaml),
   a risk score of **0.79** skips identity verification, **0.80** requires it
   and **0.95** declines the transfer.

3. **End-to-end business decisions.** A single policy can compute features
   across data sources, call external services and models, evaluate rules and
   request follow-up actions. Codel supports [seven resource types](docs/guides/policy-authoring.md#choosing-a-resource).

   `Feature` · `List` · `Service` · `Model` · `Graph` · `State` · `Action`

4. **High performance.** The native Rust engine compiles a policy once and
   shares it across threads. In the [v0.1.0 benchmark](docs/runbooks/testing.md#performance)
   on an Apple M4, evaluating 100 threshold rules took **11.83 µs** at the
   median, excluding compilation, tracing and external calls.

5. **Deterministic execution.** Policies run without an LLM. The same policy
   revision produces the same decision given the same inputs, evaluation
   time, state and external responses. [Replay](docs/sdk/engine.md#replaying-an-execution)
   uses recorded responses without calling providers again.

6. **Policy as Code.** Version policies in Git, review diffs, audit changes
   and roll back to a previous revision. [Offline tests](examples/test/fraud/transfer-verification/fixtures.json)
   check both the decision and which services the policy called.

7. **Policy plugins.** Import rules from an existing decision system as
   Codel YAML and backtest changes locally. Plugins that support export
   can turn edits back into the source format for review. Try the
   [Drools example](#edit-drools-rules-with-codel).

## Install the CLI

On macOS or Linux (glibc), run the following in Bash. Prebuilt binaries
support x64 and ARM64. No Rust toolchain is required.

```sh
curl -fsSL https://corint.ai/codel/install | bash
export PATH="$HOME/.corint/bin:$PATH"
codel --version
```

The [installer](scripts/install.sh) verifies the archive's SHA-256 checksum
and installs `codel` in `~/.corint/bin`. Add the `export` line to your shell
profile so this directory comes before older installations. To choose a
different root, pass `--prefix /absolute/path` to the installer and use
that root's `bin` directory in PATH.

You can also use `brew install corintai/tap/codel` or
`npm install -g @corint/codel-cli` (Node.js 18+).
See the [installation guide](docs/cli/README.md#installation) to inspect
the script, pin a version or download an archive.

## Run your first decision

Start in a working directory where `demo/` does not exist. Run
`codel init --help`, then use the matching command below to generate a
starter policy. You don't need to clone the repository.

| Option shown by `codel init --help` | Create the demo |
|---|---|
| `--root` (release v0.1.1) | `codel init --root demo` |
| `--policy` ([current source](docs/cli/README.md#build-from-source)) | `codel init --policy demo` |

The CLI creates the policy, input schema, sample request and expected
result in `demo/`. No database, credentials or AI service is required.
The rule in `demo/registry.yaml` sends amounts of 100 or more to review.

```yaml
decision:
  - when: facts.amount >= 100
    results: {outcome: REVIEW}
  - default: true
    results: {outcome: APPROVE}
```

From the parent of `demo/`, test the sample and try a smaller amount.

```sh
cd demo
codel test
codel execute                         # {"outcome":"REVIEW"}
printf '%s\n' '{"amount":99}' > small.json
codel execute --facts small.json      # {"outcome":"APPROVE"}
```

`codel test` checks the original request (`amount: 100`) against
`expected.json`. To inspect and replay that decision, run

```sh
codel explain --record review.json
codel replay --record review.json
```

Try changing `>= 100` to `> 100` in `registry.yaml`. Run `codel test`
again. It catches the change at exactly 100. Restore `>= 100` before
continuing.

The `codel: "0.1"` header in `registry.yaml` selects the [language version](spec/versions.json)
independently of the [CLI and SDK release](version.json).

## Try Codel in your terminal

The [interactive quickstart](docs/guides/quickstart.md) builds the CLI
from source. With Git, Bash, Python 3.11+ and stable Rust with Cargo installed, run

```sh
git clone https://github.com/corintai/Codel.git
cd Codel
./quickstart.sh
```

Press Enter twice to start with loan underwriting. Inspect the policy,
edit a request and compare the decision with the original. To go straight
to a scenario, run one of these commands from the repository root.

| Business question | Command |
|---|---|
| How much monthly debt can the applicant afford? | `./quickstart.sh -p risk --group underwrite` |
| Can we refund 601 when only 600 remains? | `./quickstart.sh -p fraud --group refund` |
| Can this device export customer data? | `./quickstart.sh -p security --group export_data` |
| Can an agent reserve a third call? | `./quickstart.sh -p agent-governance --group quota` |

Quickstart uses synthetic data and displays actions without sending them.
Run `./quickstart.sh --all` for 80 local cases without Docker or
`./quickstart.sh --all --docker` for all 112 with Docker and `psql`.
The [database guide](docs/guides/quickstart.md#test-database-bindings)
covers setup and automatic cleanup.

## Use the SDKs

Load a policy once and evaluate multiple requests in your application.
Reuse the policy you [generated with the CLI](#run-your-first-decision).
In a virtual environment, run `python3 -m pip install corint-codel`.
Run the code below from the **parent directory** of `demo/`.
The second argument fixes the evaluation time in Unix seconds.

```python
from corint_codel import Policy

with Policy("demo") as policy:
    for amount in (99, 100):
        result = policy.execute({"amount": amount}, 1767225600)
        print(amount, result["outcome"])
# 99 APPROVE
# 100 REVIEW
```

See [Python, TypeScript and Rust examples](docs/sdk/README.md) or the
[Java](docs/sdk/java.md) and [Go](docs/sdk/go.md) bindings.

## Review a policy change with an agent

Before editing the [credit utilization rule](examples/policies/risk/rules/high-utilization.yaml),
an agent can check which decisions depend on it. Run the [agent tools](docs/cli/agent-tools.md)
from the repository root with the CLI built from this checkout.

```sh
cargo build --locked -p codel-cli
target/debug/codel impact --offline -p examples/policies/risk rule.high_utilization
```

The result identifies the `repayment_risk` ruleset and the `credit_scoring`
pipeline. The rule adds 35 points at 80% utilization. With two late payments,
the [sample applicant](examples/test/risk/credit-scoring/request.json) scores
80 and receives `DECLINE`. At 79.99% the score drops to 45 and the decision
changes to `REVIEW`. Use [backtesting](docs/cli/backtesting.md) to compare a
proposed threshold against recorded requests.

## Edit Drools rules with Codel

The [sample plugin](examples/plugins/drools/drools.py) imports two
[Drools rules](examples/plugins/drools/purchase.drl) into one Codel pipeline.
Raise the review threshold from 100 to 120 in Codel and the plugin updates
both DRL conditions, `>= 120` and `< 120`. A purchase of 110 now gets
`APPROVE`, while 120 still gets `REVIEW`.

Run the demo from the repository root with Bash, Python 3.9+ and Cargo.
It creates a new `drools-demo/` directory with its own plugin registry.
The original DRL stays intact. No JVM or database is required.

```sh
cargo build --locked -p codel-cli
export PATH="$PWD/target/debug:$PATH"
bash examples/plugins/drools/demo.sh
cat drools-demo/exported/native/purchase.drl
```

The demo verifies the export offline, imports the new DRL and compares the
result with the edited Codel files. It prints the DRL diff and decisions
for six amounts. The example supports only this pair of complementary
amount checks. See the [plugin usage guide](docs/cli/plugins.md) to inspect
the results or the [development guide](docs/guides/plugin-development.md)
to implement the conversion.

## Learn more

- [Write a policy](docs/guides/policy-authoring.md) · [Explore the examples](docs/examples.md) · [Model business decisions](docs/domain-modeling.md)
- [CLI reference](docs/cli/README.md) · [Runtime configuration](docs/runtime/README.md) · [Architecture](docs/architecture.md)
- [Performance](docs/runbooks/testing.md#performance) · [Release runbook](docs/runbooks/releasing.md)

## License

Codel is licensed under the [Apache License, Version 2.0](LICENSE), including
the language specification, schemas and examples. Corint Decision is a
separate product with its own terms.
