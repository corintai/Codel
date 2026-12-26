<h1 align="center">
  <img src="../../assets/brand/codel-logo.png" alt="Codel" width="360">
</h1>

<p align="center">Corint Decision Language</p>
<p align="center"><strong>AI 编写策略，引擎确定性执行。</strong></p>

Codel 是一门开源决策语言，配套的执行引擎由 Rust 编写。你和 AI 智能体都可以用 YAML 编写策略，指定要获取哪些数据、应用哪些规则，以及请求执行哪些动作。同一份策略可以在命令行和应用中运行，用来判断是否批准贷款、登录时是否需要额外验证，或是否允许智能体动用预算。

[安装 CLI](#安装-cli) · [首次决策](#运行第一次决策) · [交互式示例](#在终端体验-codel) · [插件](#用-codel-修改-drools-规则) · [文档](../README.md) · [语言规范](../../spec/README.md) · [English](../../README.md)

<a id="为什么选择-codel"></a>

## 六大核心特性

1. **AI 原生**　Codel 专为大语言模型（LLM）设计。AI 智能体可以借助[语言规范](../../spec/0.1/overall.md)、[模式定义](../../spec/0.1/schema/authoring.json)和[工具包](../../skills/codel-toolkit/SKILL.md)生成、修改和测试策略。

2. **简洁易读**　使用 YAML 描述复杂业务决策，让人也能轻松读懂。例如，在这份[转账策略](../../examples/policies/fraud/pipelines/transfer-verification.yaml)中，风险评分为 **0.79** 时跳过身份验证，**0.80** 时需要验证，**0.95** 时拒绝转账。

3. **业务决策完备性**　一份策略就能[跨数据源计算特征](policy-authoring.md#choosing-a-resource)，查询名单和关系图谱，调用外部服务和模型，更新状态并请求后续动作。

   `Feature` · `List` · `Service` · `Model` · `Graph` · `State` · `Action`

4. **高效执行**　Rust 引擎支持多线程共享已编译的策略，执行时无需调用大语言模型。策略版本、输入、求值时间、状态和外部响应相同时，决策结果一致。在 Apple M4 上的 [v0.1.0 基准测试](../runbooks/testing.md#performance)中，执行 100 条阈值规则的耗时中位数为 **11.83 微秒**，不含编译、轨迹记录和外部调用。

5. **插件扩展机制**　通过[插件](plugin-development.md)接入现有决策系统，导入规则并在本地回测策略变更。[Drools 双向转换示例](#用-codel-修改-drools-规则)展示了插件如何将修改后的策略导出为原格式。

6. **Policy as Code**　策略即代码。用 Git 统一管理策略和测试，审查变更，通过[离线测试](../../examples/test/fraud/transfer-verification/fixtures.json)验证决策结果和服务调用，必要时回滚到历史版本。

## 安装 CLI

在 macOS 或使用 glibc 的 Linux 上，打开 Bash 并运行以下命令。预编译版本支持 x64 和 ARM64，无需安装 Rust 工具链。

```sh
curl -fsSL https://corint.ai/codel/install | bash
export PATH="$HOME/.corint/bin:$PATH"
codel --version
```

[安装脚本](../../scripts/install.sh)会核对压缩包的 SHA-256 校验和，并将 `codel` 安装到 `~/.corint/bin`。请将上面的 `export` 命令添加到 shell 配置文件中，让新目录排在旧安装之前。自定义根目录时可运行 `bash scripts/install.sh --prefix /opt/corint`，并将 `/opt/corint/bin` 加入 PATH。

也可以运行 `brew install corintai/tap/codel` 或 `npm install -g @corint/codel-cli`（需要 Node.js 18 或更高版本）。如需查看脚本、指定版本或下载压缩包，请参阅[安装指南](../cli/README.md#installation)。

## 运行第一次决策

选择一个尚无 `demo/` 子目录的工作目录。运行 `codel init --help`，根据帮助信息中显示的选项，使用下表中对应的命令生成入门策略。无需克隆仓库。

| `codel init --help` 显示的选项 | 创建示例的命令 |
|---|---|
| `--root`（发布版 v0.1.1） | `codel init --root demo` |
| `--policy`（[当前源码](../cli/README.md#build-from-source)） | `codel init --policy demo` |

CLI 会在 `demo/` 中生成策略、输入字段定义、示例请求和预期结果。这个示例无需数据库、凭据或 AI 服务。根据 `demo/registry.yaml` 中的规则，金额大于或等于 100 的请求会进入人工复核。

```yaml
decision:
  - when: facts.amount >= 100
    results: {outcome: REVIEW}
  - default: true
    results: {outcome: APPROVE}
```

在 `demo/` 的上一级目录运行以下命令，先测试示例，再试一个较小的金额。

```sh
cd demo
codel test
codel execute                         # {"outcome":"REVIEW"}
printf '%s\n' '{"amount":99}' > small.json
codel execute --facts small.json      # {"outcome":"APPROVE"}
```

`codel test` 会将原始请求（`amount: 100`）的决策结果与 `expected.json` 中的预期结果进行比较。运行以下命令可以查看并回放这次决策。

```sh
codel explain --record review.json
codel replay --record review.json
```

[回放](../sdk/engine.md#replaying-an-execution)使用已记录的响应，无需再次调用外部服务。

试着把 `registry.yaml` 中的 `>= 100` 改成 `> 100`，再运行 `codel test`。测试会发现，金额恰好为 100 时，决策结果发生了变化。继续之前，请将条件恢复为 `>= 100`。

`registry.yaml` 文件开头的 `codel: "0.1"` 指定了[语言版本](../../spec/versions.json)，它与 [CLI 和 SDK 的发布版本](../../version.json)相互独立。

## 在终端体验 Codel

[交互式入门脚本](quickstart.md)会从源码构建 CLI。安装 Git、Bash、Python 3.11 或更高版本，以及带 Cargo 的稳定版 Rust 后，运行以下命令。

```sh
git clone https://github.com/corintai/Codel.git
cd Codel
./quickstart.sh
```

连续按两次回车即可进入贷款还款能力评估场景。你可以查看策略、修改请求，并将新的决策结果与原结果进行比较。也可以在仓库根目录运行下表中的命令，直接进入指定场景。

| 业务问题 | 命令 |
|---|---|
| 申请人每月能承担多少还款额？ | `./quickstart.sh -p risk --group underwrite` |
| 剩余可退款金额只有 600，还能退 601 吗？ | `./quickstart.sh -p fraud --group refund` |
| 这台设备可以导出客户数据吗？ | `./quickstart.sh -p security --group export_data` |
| 智能体可以预留第三次调用的额度吗？ | `./quickstart.sh -p agent-governance --group quota` |

入门脚本使用合成数据，只展示策略返回的动作，不会实际发送动作请求。运行 `./quickstart.sh --all` 可执行 80 个本地用例，无需 Docker。安装 Docker 和 `psql` 后，运行 `./quickstart.sh --all --docker` 可执行全部 118 个用例。[数据库测试指南](quickstart.md#test-database-bindings)介绍了环境配置和自动清理流程。

## 体验 Codel Playground

在 macOS 或 Linux 上准备好 Node.js 22.13 或更高版本、npm、Python 3.11 或更高版本和带 Cargo 的稳定版 Rust，然后在仓库根目录运行以下命令。

```sh
npm --prefix web ci
npm --prefix web start
```

打开 [Codel Playground](http://127.0.0.1:3200) 即可体验 80 个本地用例。界面默认为英文，可切换为简体中文。将首个请求的 `installment` 改为 `4000`，运行后与原始结果对比。[Playground 指南](quickstart.md#codel-playground)介绍了 CLI 执行方式、状态和运行历史。

跟随首次使用引导，或打开**场景指南**查看策略设计、预期结果与语法文档。运行后，选择**获取代码**即可复制 CLI、Python 或 TypeScript 调用示例，并下载可离线回放的项目。压缩包包含请求和记录的响应，请使用合成数据。在**运行历史**中可以选择刷新后在当前标签页保留最近的运行和测试数据。

切换到 **Docker** 可体验全部 118 个用例。安装 Docker CLI 和 `psql`，在 macOS 上安装 Colima，在 Linux 上使用本机 Docker Engine。Playground 会按需启动 Colima，显示容器状态，默认在每次运行结束后清理容器。选择**标签页内复用**可保留容器，直到手动结束会话或空闲十分钟。

打开**资源管理**可查看绑定并修改测试数据。在**执行轨迹**中查看决策步骤、规则命中情况和条件比较结果。**假设分析**可预览输入变化对决策的影响，不会投递动作。搜索 **Redis** 可查询设备风险分，搜索 **ClickHouse** 可统计最近一小时的退款申请。试试**项目进度发给外部收件人**用例，可向临时 Kafka 实例投递消息并查看从主题回读的内容。

## 使用 SDK

在应用中加载一次策略，就可以处理多个请求。下面的示例复用[由 CLI 生成的入门策略](#运行第一次决策)。在虚拟环境中运行 `python3 -m pip install corint-codel`，然后在 **`demo/` 的上一级目录** 运行以下代码。第二个参数是以秒为单位的 Unix 时间戳，用于固定求值时间。

```python
from corint_codel import Policy

with Policy("demo") as policy:
    for amount in (99, 100):
        result = policy.execute({"amount": amount}, 1767225600)
        print(amount, result["outcome"])
# 99 APPROVE
# 100 REVIEW
```

参阅 [Python、TypeScript 和 Rust 示例](../sdk/README.md)，或查看 [Java](../sdk/java.md) 和 [Go](../sdk/go.md) 绑定。

## 与智能体一起审查策略变更

修改[信用额度使用率规则](../../examples/policies/risk/rules/high-utilization.yaml)之前，智能体可以先检查哪些决策依赖这条规则。在仓库根目录运行以下命令，从当前源码构建 CLI 并使用[智能体工具](../cli/agent-tools.md)。

```sh
cargo build --locked -p codel-cli
target/debug/codel impact --offline -p examples/policies/risk rule.high_utilization
```

结果会列出 `repayment_risk` 规则集和 `credit_scoring` 流程。信用额度使用率达到 80% 时，这条规则会加 35 分。[示例申请人](../../examples/test/risk/credit-scoring/request.json)有两次逾期还款记录，总分为 80，审批结果为 `DECLINE`。当使用率降至 79.99% 时，总分降至 45，审批结果变为 `REVIEW`。可以用已记录的请求进行[回测](../cli/backtesting.md)，比较调整阈值前后的决策结果。

## 用 Codel 修改 Drools 规则

[示例插件](../../examples/plugins/drools/drools.py)将两条 [Drools 规则](../../examples/plugins/drools/purchase.drl)导入为一个 Codel 决策流程。把 Codel 中的人工复核阈值从 100 调高到 120，导出时插件会同步更新 DRL 中的两个条件，分别改为 `>= 120` 和 `< 120`。金额为 110 的交易会从人工复核变为通过（`APPROVE`），金额为 120 的交易仍需复核（`REVIEW`）。

准备好 Bash、Python 3.9 或更高版本和 Cargo 后，在仓库根目录运行以下命令。脚本会新建 `drools-demo/` 目录并使用独立的插件注册表，保留原始 DRL 文件。运行示例无需 JVM 或数据库。

```sh
cargo build --locked -p codel-cli
export PATH="$PWD/target/debug:$PATH"
bash examples/plugins/drools/demo.sh
cat drools-demo/exported/native/purchase.drl
```

脚本会离线复核导出结果，再将新的 DRL 导入 Codel，与修改后的策略文件逐一比对。终端会显示 DRL 的变更和六个金额对应的决策结果。示例只支持这对互补的金额判断条件。参阅[插件使用指南](../cli/plugins.md)查看运行结果，或阅读[插件开发指南](plugin-development.md)了解如何实现双向转换。

## 了解更多

- [编写策略](policy-authoring.md) · [浏览示例](../examples.md) · [业务决策建模](../domain-modeling.md)
- [CLI 参考](../cli/README.md) · [运行时配置](../runtime/README.md) · [架构](../architecture.md)
- [性能](../runbooks/testing.md#performance) · [发布手册](../runbooks/releasing.md)

## 许可证

Codel 采用 [Apache 许可证 2.0 版](../../LICENSE)，适用范围包括语言规范、模式定义和示例。Corint Decision 是独立产品，适用其自身的许可条款。

<!--
## 修订记录

| 日期 | 变更 |
| --- | --- |
| 2026-12-26 | 补充 Codel Playground 场景指南、回放示例、资源管理和容器复用。 |
| 2026-12-25 | 同步本地策略模拟器的启动命令和试用示例。 |
| 2026-12-24 | 将性能与确定性合并为“高效执行”，紧接着介绍插件扩展机制，突出六项核心特点。 |
| 2026-12-23 | 同步策略插件特性、Drools 双向转换演示和插件使用与开发指南。 |
| 2026-12-22 | 更新默认安装目录与自定义路径用法。 |
| 2026-12-22 | 首次决策和 SDK 示例共用 CLI 生成的入门策略。 |
| 2026-12-22 | 同步英文 README 的章节、示例和链接，按六大核心特点介绍 Codel。 |
| 2026-12-22 | 将首页的中文说明移至独立指南。 |
-->
