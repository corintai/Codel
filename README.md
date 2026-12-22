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

[Install](#install-the-cli) · [First decision](#run-your-first-decision) · [Interactive examples](#try-codel-in-your-terminal) · [Documentation](docs/README.md) · [Specification](spec/README.md) · [中文说明](#中文说明)

## Why Codel?

In this [transfer policy](examples/policies/fraud/pipelines/transfer-verification.yaml),
a risk score of **0.79** skips identity verification, **0.80** requires it
and **0.95** declines the transfer. The same policy defines when to call
the verification service and how to handle its response.

- **Write with an agent, review in Git.** The [spec](spec/0.1/overall.md),
  [schemas](spec/0.1/schema/authoring.json) and [toolkit](skills/codel-toolkit/SKILL.md)
  guide edits. The compiler checks types, references and control flow.
- **Run without an LLM.** The Rust engine evaluates the policy. You choose
  where to call a model. [Bindings](docs/runtime/bindings.md) keep database
  and service configuration separate from the rules.
- **Test what happened.** A low-risk transfer and a verified transfer can
  both return `APPROVE`. [Offline tests](examples/test/fraud/transfer-verification/fixtures.json)
  check the reason and whether the verification service was called.
- **Reproduce a decision.** Inspect the trace and replay the same policy
  revision with the recorded facts, evaluation time and provider responses.
  Replay makes no new provider calls.

## Install the CLI

On macOS or Linux (glibc), run the following in Bash. Prebuilt binaries
support x64 and ARM64. No Rust toolchain is required.

```sh
curl -fsSL https://corint.ai/codel/install | bash
export PATH="$HOME/.local/bin:$PATH"
codel --version
```

The [installer](scripts/install.sh) verifies the archive's SHA-256 checksum
and installs `codel` in `~/.local/bin`. Add the `export` line to your shell
profile if that directory is missing from your PATH.

You can also use `brew install corintai/tap/codel` or
`npm install -g @corint/codel-cli` (Node.js 18+).
See the [installation guide](docs/cli/README.md#installation) to inspect
the script, pin a version or download an archive.

## Run your first decision

Run `codel init --help` and use the matching command below to create
`demo/`. If you're in this repository, use the existing [demo](demo/)
and skip initialization.

| Option shown by `codel init --help` | Create the demo |
|---|---|
| `--root` (release v0.1.1) | `codel init --root demo` |
| `--policy` ([current source](docs/cli/README.md#build-from-source)) | `codel init --policy demo` |

The demo needs no database, credentials or AI service. This excerpt from
its [policy](demo/registry.yaml) sends amounts of 100 or more to review.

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
In a virtual environment, run `python3 -m pip install corint-codel`. Then run this
from the directory **containing** `demo/`. The second argument fixes the
evaluation time in Unix seconds.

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

## Learn more

- [Write a policy](docs/guides/policy-authoring.md) · [Explore the examples](docs/examples.md) · [Model business decisions](docs/domain-modeling.md)
- [CLI reference](docs/cli/README.md) · [Runtime configuration](docs/runtime/README.md) · [Architecture](docs/architecture.md)
- [Performance](docs/runbooks/testing.md#performance) · [Release runbook](docs/runbooks/releasing.md)

## 中文说明

Codel 是一门开源决策语言，配套的执行引擎由 Rust 编写。你可以自己编写 YAML 策略，也可以让 AI 智能体协助起草。策略定义要查询的数据、判断条件和后续动作。执行策略无需调用大语言模型，同一份策略可以在命令行和应用中运行。

### 从贷款审批开始

准备好 Bash、Python 3.11 或更高版本，以及带 Cargo 的稳定版 Rust。在仓库根目录运行以下命令，首次运行时脚本会从源码构建命令行工具。

```sh
./quickstart.sh -p risk --group underwrite
```

在这组[贷款审批用例](examples/test/risk/cases.json)中，申请人月收入为 10,000 元，已有月还款额为 2,000 元。[审批策略](examples/policies/risk/pipelines/underwrite.yaml)将已有月还款额与新增月供相加，再除以月收入。保持其他条件不变，新增月供只差 1 元就可能改变审批结果。

| 新增月供 | 月还款总额占收入的比例 | 审批结果 |
|---:|---:|---|
| 2,000 元 | 40% | 通过（`APPROVE`） |
| 2,001 元 | 40.01% | 人工复核（`REVIEW`） |
| 4,000 元 | 60% | 拒绝（`DECLINE`） |

### 浏览其他示例

运行 `./quickstart.sh`，从英文菜单中选择信贷风控、反欺诈、数据安全或智能体治理场景。示例使用合成数据，只展示策略返回的动作，不实际发送通知或发起交易。

- [策略](examples/policies/)定义如何决策，[资源绑定](examples/config/)指定数据和服务的来源，[测试用例](examples/test/)给出请求和预期结果。
- 使用 `--group` 指定流程 ID，使用 `--case` 指定用例 ID 或唯一的英文名称。脚本中建议使用稳定的用例 ID。运行 `./quickstart.sh -p agent-governance --group quota --case quota-exhausted`，可以看到同一任务的第三次工具调用申请为何被暂缓。
- 运行 `./quickstart.sh --all` 可验证全部 80 个本地用例。要运行包含数据库场景的全部 112 个用例，请参阅[数据库测试指南](docs/guides/quickstart.md#test-database-bindings)。

## License

Codel is licensed under the [Apache License, Version 2.0](LICENSE), including
the language specification, schemas and examples. Corint Decision is a
separate product with its own terms.
