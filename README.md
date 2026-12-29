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

[Install](#install-the-cli) · [First decision](#run-your-first-decision) · [CLI test cases](#try-codel-in-your-terminal) · [Backtesting](docs/cli/backtesting.md#backtest-a-policy-change) · [Web Playground](#try-codel-playground) · [Plugins](#edit-drools-rules-with-codel) · [Documentation](docs/README.md) · [Specification](spec/README.md) · [简体中文](docs/guides/quickstart-zh.md)

<a id="why-codel"></a>

## Six core features

1. **AI-native.** Codel is designed for LLMs. AI agents can use the
   [language specification](spec/0.1/overall.md), [schemas](spec/0.1/schema/authoring.json)
   and [toolkit](skills/codel-toolkit/SKILL.md) to generate, edit and test policies.

2. **Simple, readable YAML.** Reviewers can follow complex decisions directly
   in the policy. In this [transfer policy](examples/policies/fraud/pipelines/transfer-verification.yaml),
   a risk score of **0.79** skips identity verification, **0.80** requires it
   and **0.95** declines the transfer.

3. **End-to-end business decisions.** One policy can [compute features across
   data sources](docs/guides/policy-authoring.md#choosing-a-resource), check
   lists, query graphs, call services and models, update state and request
   follow-up actions.

   `Feature` · `List` · `Service` · `Model` · `Graph` · `State` · `Action`

4. **Efficient execution.** The Rust engine shares compiled policies across
   threads and runs without an LLM. For the same policy revision, inputs,
   evaluation time, state and external responses, the decision is deterministic.
   In the [v0.1.0 benchmark](docs/runbooks/testing.md#performance) on an Apple M4,
   100 threshold rules took **11.83 µs** at the median, excluding compilation,
   tracing and external calls.

5. **Plugin extensibility.** Use [plugins](docs/guides/plugin-development.md)
   to import rules from existing decision systems and backtest changes locally.
   The [Drools example](#edit-drools-rules-with-codel) shows how a plugin
   can also export edits back to the original format.

6. **Policy as Code.** Keep policies and tests together in Git. Review
   changes, run [offline tests](examples/test/fraud/transfer-verification/fixtures.json)
   to verify decisions and service calls, and roll back to any previous revision.

## Install the CLI

Choose one installation method. [Build from GitHub](#build-from-github)
to work with the latest examples and Playground, or
[install a prebuilt binary](#install-a-prebuilt-binary) to run policies
without a Rust toolchain. Both methods below install `codel` in
`~/.corint/bin` by default.

### Build from GitHub

On macOS or Linux, install Git, [stable Rust with Cargo](https://rustup.rs/)
and a C compiler and linker. On macOS, run `xcode-select --install` for
the command line tools. On Debian or Ubuntu, install `git` and
`build-essential`. The first build downloads dependencies from crates.io.

```sh
git clone https://github.com/corintai/Codel.git
cd Codel
cargo install --locked --path packages/codel-cli --root "$HOME/.corint"
export PATH="$HOME/.corint/bin:$PATH"
codel --version
```

Keep the checkout for the [terminal examples](#try-codel-in-your-terminal).
The native CLI and [Playground](#try-codel-playground) run without Python or Node.js.

Standard is the default and includes SQLite and HTTP/HTTPS. Add
`--features all-connectors` to the Cargo install command for Full with all
15 optional connectors, or `--features postgres,redis` for a custom build.
Run `codel --version` to see the version and edition (Standard, Full or Custom).
Use `codel version` for the build ID, `codel version --json` for machine-readable
metadata and `codel capabilities` for the
[compiled connectors](docs/runtime/connectors.md#build-selection).

### Install a prebuilt binary

The [installer](scripts/install.sh) supports macOS and Linux (glibc) on
x64 and ARM64. It needs Bash, `curl`, `tar`, `awk` and either `sha256sum`
or `shasum`. It downloads the matching archive from
[GitHub Releases](https://github.com/corintai/Codel/releases/latest)
and verifies its SHA-256 checksum before installing the executable.

```sh
curl -fsSL https://corint.ai/codel/install | bash
export PATH="$HOME/.corint/bin:$PATH"
codel --version
```

You can also use `brew install corintai/tap/codel` or
`npm install -g @corint/codel-cli` (Node.js 18+). See the
[installation guide](docs/cli/README.md#installation) to inspect the script,
pin a version, change the install directory or install an archive manually.

### Choose Standard or Full

The standalone installer defaults to **Standard**. To install **Full**
directly, use the Full command on the [GitHub Releases](https://github.com/corintai/Codel/releases)
page for your release. Check which connectors are available and try the built-in examples.

```sh
codel capabilities
codel playground --examples
```

| Edition | Live Playground cases | Archive suffix |
| --- | --- | --- |
| Standard | 80 local cases, including SQLite and HTTP/HTTPS | `-arm64.tar.gz` or `-x64.tar.gz` |
| Full | All 118 cases, including 38 that require Docker | `-arm64-full.tar.gz` or `-x64-full.tar.gz` |

Both editions can replay all 118 cases without Docker. To switch an existing
standalone installation, stop Playground and choose one command below.

```sh
codel upgrade --full       # Add all 15 optional connectors
codel upgrade --standard   # Return to the smaller CLI
codel upgrade --rollback   # Restore the previous binary offline
```

Switching editions keeps the version number. Normal upgrades keep the
edition. For a separate installation alongside Homebrew or npm, append
`--prefix "$HOME/.codel-full"` to the Full installer command and
run `"$HOME/.codel-full/bin/codel" playground --examples`.
See [upgrade options](docs/cli/README.md#upgrade) for details.

### Verify your installation

For either method above, add the `export PATH` line to your shell profile
(such as `~/.zshrc` or `~/.bashrc`) to keep it across sessions. Run
`command -v codel` to check which binary your shell uses. The CLI is ready
to use without starting a service.

## Run your first decision

Both installations include a starter policy. In a directory where
`demo/` does not exist, create the example and run its test. This works
without a checkout, a database or credentials.

```sh
mkdir demo && cd demo
codel init
codel test                            # {"outcome":"REVIEW"}
codel execute                         # {"outcome":"REVIEW"}
printf '%s\n' '{"amount":99}' > small.json
codel execute --facts small.json      # {"outcome":"APPROVE"}
```

`codel init` generates the policy, input schema, sample request and
expected result. `codel test` checks the request in `request.json`
against `expected.json`. The sample amount is 100, exactly the threshold
for review in `registry.yaml`.

```yaml
decision:
  - when: facts.amount >= 100
    results: {outcome: REVIEW}
  - default: true
    results: {outcome: APPROVE}
```

To inspect and [replay](docs/sdk/engine.md#replaying-an-execution) the
original decision without calling providers again, run these commands
in `demo/`.

```sh
codel explain --record review.json
codel replay --record review.json
```

Try changing `>= 100` to `> 100` in `registry.yaml`. Run `codel test`
again. It catches the change at exactly 100. Restore `>= 100` and run
`cd ..` to return to the parent directory.

The `codel: "0.1"` header in `registry.yaml` selects the [language version](spec/versions.json)
independently of the [CLI and SDK release](version.json).

## Try Codel in your terminal

### Get the example files

The interactive terminal scripts live in the repository.
If you built from source, return to your `Codel` directory. If you
installed a binary and have no checkout, use Git to get the examples.

```sh
git clone https://github.com/corintai/Codel.git
cd Codel
```

### Run a test case

The [interactive examples](docs/guides/quickstart.md#steps) require
Bash and Python 3.11+. From the repository root, use the installed CLI.

```sh
./quickstart.sh --cli codel
```

Press Enter twice for **Credit Risk → Loan affordability check**.
Select case **3** to see why a monthly installment of $2,001 triggers
`REVIEW`. Press **t** to inspect the trace or **e** to edit `installment`.
Enter `2000` to see the decision change to `APPROVE`. Press **q** to quit.

To replay the first three cases without the menu, run

```sh
./quickstart.sh --cli codel -p risk --group underwrite --case above-40-percent
```

The script runs through the selected case in order. Omit `--case` to run
the full scenario. If the installed CLI is older than the examples, omit
`--cli codel` to build from this checkout using the
[source prerequisites](#build-from-github).

| Business question | Command |
|---|---|
| How much monthly debt can the applicant afford? | `./quickstart.sh --cli codel -p risk --group underwrite` |
| Can we refund 601 when only 600 remains? | `./quickstart.sh --cli codel -p fraud --group refund` |
| Can this device export customer data? | `./quickstart.sh --cli codel -p security --group export_data` |
| Can an agent reserve a third call? | `./quickstart.sh --cli codel -p agent-governance --group quota` |

Quickstart uses synthetic data and displays actions without sending them.
Run `./quickstart.sh --cli codel --all` for 80 local cases without Docker or
`./quickstart.sh --cli codel --all --docker` for all 118 with Full, Docker and `psql`.
The [database guide](docs/guides/quickstart.md#test-database-configuration)
covers setup and automatic cleanup.

## Try Codel Playground

The native CLI includes the web app, Rust server and 118 example cases.
To try the examples from any directory, run

```sh
codel playground --examples
```

The server listens on `127.0.0.1:3220` by default and picks a free port if
3220 is busy. To choose a port, run `codel playground --examples --port 4180`.
If the browser does not open, use the full URL printed in the terminal.
Keep that link private. Select **简体中文** in the language menu
to switch from English to Chinese. Press Ctrl+C to stop the server.
If your release lacks this command, [build from GitHub](#build-from-github).

### Choose a policy

Run `codel playground` in a policy directory or a repository containing
`policies/` and `config/`. In an empty directory it opens the built-in examples.
From the parent directory of the [starter policy](#run-your-first-decision),
run `codel playground -p demo` to open it directly.

To edit your own copy of the examples, export them to a new or empty
directory, then open it as a repository.

```sh
codel playground --export-examples my-lab
codel playground --repo my-lab
```

[Local projects](docs/cli/README.md#offline-playground), including exported
copies, open offline by default. Edits in the browser leave source files
unchanged. See [live project setup](docs/cli/README.md#live-playground)
before connecting a trusted project to test services.

### Simulate or replay a case

Built-in examples use fresh synthetic data by default. Playground selects
the environment for each scenario. **Run locally** covers 80 cases without
a checkout, Python, Node.js or Docker. The other 38 need external connectors
and Docker for fresh results. Selecting a case alone never downloads software
or starts containers.

On Standard, select **Upgrade to run** and review the installation path.
**Upgrade and run** installs Full, reconnects the tab and continues with
your edited request. Cancel to stay on Standard and replay the case.
The prompt applies only to built-in examples. All 118 recordings work in both editions.

Choose **Replay case** to use recorded time and responses without starting
services. After editing the request or policy, choose **Use recorded data**
to try the change against those responses. **Run history → Replay** uses
the saved request and policy draft. Replays never deliver actions.
To disable live simulation for the whole session, run
`codel playground --examples --offline`.

### See why $1 changes a decision

1. Select **Credit Risk → Loan affordability check → Low debt burden**.
   Click the book icon to open the **Scenario guide**. Suppose the applicant
   earns $10,000 a month and already pays $2,000 a month toward other loans.
2. Set `installment` to `2000` and select **Run locally**. Monthly payments
   reach exactly 40% of income. **Overview** shows `APPROVE`.
3. Change `installment` to `2001` and run again. **Compare** shows what
   changed. In **Trace**, open decision row 4 to see the strict `> 40%`
   check in the policy drawer. The result is now `REVIEW`.
4. Open **What-if**, select `facts.installment` and enter `4000`. At 60%
   the preview shows `DECLINE`. **Find boundaries** probes the selected
   range without delivering actions. **Apply to editor** copies the change
   into the request.

**Request** shows the input used for that run. **Response** lets you copy
the CLI response. Select an action in **Overview** to see its parameters
and delivery status in **Actions**. To try a policy change, open a decision
row in **Trace**, choose **Edit**, then **Run with changes**. This runs a
temporary copy. **Check all** tests every case in the current scenario.

### Save a test or replay a run

- In **Compare** or after a **What-if** preview, select **Export test case**.
  Choose **Basic checks** for the outcome, output fields and required actions,
  or **Strict checks** for the full decision, rule events and resource calls.
  Download the ZIP and follow its `README.md` for offline verification or
  ordered replay.
- Choose **Get code → Download project** for a [replayable project](docs/guides/playground-export.md)
  with the policy, request, recorded responses and CLI, Python and TypeScript
  examples. In **Run history**, choose **Keep in this tab** to retain recent
  runs and test data across reloads.

### Try Docker services

In Full, select a Docker case and choose **Run with Docker**. Selecting a case alone
does not start containers. **Replay all** checks a whole Docker scenario from recordings.
Install the Docker CLI and start the local Docker engine. On macOS,
Playground can also start Colima on demand. The CLI initializes each
container and shows its status. No host database clients are required.

Open **Resources** to inspect resources and edit test data. Search for
**Redis** to try device scoring or **ClickHouse** to count recent refunds.
Choose **Update for an external recipient** and **Test delivery locally**, then open **Actions**
to inspect the message read back from the temporary Kafka broker.

By default, **Reuse in this tab** keeps containers until you select **End
session** or the session is idle for ten minutes. To remove containers after each run,
choose **Clean up after run**. See the [Playground guide](docs/guides/quickstart.md#codel-playground)
for more examples.

### Develop the Playground

To change the Playground itself, use Node.js 22.13+, npm and stable Rust
with Cargo. From the repository root, install dependencies once and again
when the lockfile changes, then start development.

```sh
npm --prefix web ci
npm --prefix web run dev
```

Vite opens the built-in examples on port 3200 or the next free port.
The command builds and starts the Rust backend on a separate free port.
React and CSS edits update in the browser. Saving Rust code triggers a
rebuild and reloads the page on success. No global CLI reinstall
is needed. See the [development guide](docs/guides/quickstart.md#develop-the-playground)
to update bundled examples or export runs before a restart.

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
[Java](docs/sdk/java.md) and [Go](docs/sdk/go.md) SDKs.
For policies that use providers, [load the resource configuration](docs/sdk/README.md#resource-configuration)
from a file or an in-memory document. In Python, pass `resources=path` to
`Policy` or `Engine`. In Rust, load `ResourceConfig::from_file(path)?`.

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
changes to `REVIEW`. Use backtesting to compare a
proposed threshold against recorded requests.

An agent can read [Risk resources](examples/config/risk/resources.yaml) and
check contracts offline. The engine builds the Catalog in memory. Run the
last command only to share or compare public contracts. Pass the resource
configuration to `--resources`. The exported JSON snapshot cannot be used
as input to that option. Playground replay packages include their own contracts.

For `execute` and `explain`, the same `--resources FILE` selects live
providers by default. Add `--offline` or supply a fixture to check contracts
without contacting providers.

```sh
resources=examples/config/risk/resources.yaml
target/debug/codel compile --offline -p examples/policies/risk --resources "$resources"
target/debug/codel catalog export --offline --resources "$resources" --output risk-snapshot.json
```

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
