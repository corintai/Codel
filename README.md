<h1 align="center">
  <img src="assets/brand/codel-logo.png" alt="Codel" width="360">
</h1>

<p align="center">Corint Decision Language</p>
<p align="center"><strong>AI-Written Policies. Deterministic Decisions.</strong></p>

Codel is an open-source decision language and Rust engine for risk management,
fraud prevention, security and AI agent governance. Write a YAML policy that
defines what data to fetch, how to evaluate it and what action to request.
Run it from the command line or embed it in your application.

[Documentation](docs/README.md) · [Examples](docs/examples.md) · [Specification](spec/README.md) · [Performance](docs/runbooks/testing.md#performance)

## Try Codel in your terminal

With Bash, Python 3.11+ and stable Rust installed, run the
[interactive quickstart](docs/guides/quickstart.md).

```sh
git clone https://github.com/corintai/Codel.git
cd Codel
./quickstart.sh
```

Press Enter twice to explore loan underwriting. Compare decisions, inspect
the policy and change a payment to see when approval turns into review.
The script builds the CLI on first use. Run `./quickstart.sh --all` for 80
local cases without Docker. Run `./quickstart.sh --all --docker` for all
112 cases with Docker and `psql`. [Database scenarios](docs/guides/quickstart.md#test-database-bindings)
create and remove synthetic data. With `--configured`, SQL uses test servers
and Neo4j still runs in a disposable Docker container.

## Install the CLI

On macOS or Linux (glibc), install with Homebrew or npm, or [download a verified release](docs/cli/README.md#download-a-release).

- Homebrew — `brew install corintai/tap/codel`
- npm (Node.js 18+) — `npm install -g @corint/codel-cli`

## Run your first decision

Run `codel --help` to list commands. In this checkout, running `codel`
alone also shows the list. Use `codel test --help` to see the test options.

In an empty directory, run all three commands. The source checkout already
includes [`demo/`](demo/), so start with `codel test` there.

```sh
codel init --policy demo
codel test --policy demo
codel explain --policy demo --facts request.json
```

Use `--policy` (`-p`) to select one directory containing a Registry. The default
is the current directory. Relative `--facts` (`-f`) paths start in that directory.
For example, `codel execute -p demo -f request.json` and
`(cd demo && codel execute)` run the same request.

The sample amount of 100 returns `REVIEW`. In your own copy, change it to
99 in `demo/request.json` and run `codel execute -p demo` to get `APPROVE`.
The test will now fail because `demo/expected.json` still expects review.

The Registry declares `codel: "0.1"` once for all imported files in this
checkout. The [language version](spec/versions.json) and the CLI and SDK
[release version](version.json) are tracked separately. The published
[v0.1.0 binaries](https://github.com/corintai/Codel/releases/tag/v0.1.0)
use the earlier `codel: "0.2"` declaration. To run examples from this
checkout, [build the CLI from source](docs/cli/README.md#build-from-source).

## Use the SDKs

Load a policy once and evaluate requests in your application. Start with
[the same demo in Python, TypeScript or Rust](docs/sdk/README.md).
[Java](docs/sdk/java.md) and [Go](docs/sdk/go.md) use the shared native library.

## Example rule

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

## Learn more

- [Write a policy](docs/guides/policy-authoring.md) · [Model business decisions](docs/domain-modeling.md)
- [CLI reference](docs/cli/README.md) · [Runtime configuration](docs/runtime/README.md) · [Architecture](docs/architecture.md)
- [Agent toolkit](skills/codel-toolkit/SKILL.md) · [Release runbook](docs/runbooks/releasing.md)

## License

Codel is licensed under the [Apache License, Version 2.0](LICENSE), including
the language specification, schemas and examples. Corint Decision is a
separate product with its own terms.
