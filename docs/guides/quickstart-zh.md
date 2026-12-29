<h1 align="center">
  <img src="../../assets/brand/codel-logo.png" alt="Codel" width="360">
</h1>

<p align="center">Corint Decision Language</p>
<p align="center"><strong>AI 编写策略，引擎确定性执行。</strong></p>

Codel 是一门开源决策语言，配套的执行引擎由 Rust 编写。你和 AI 智能体都可以用 YAML 编写策略，指定要获取哪些数据、应用哪些规则，以及请求执行哪些动作。同一份策略可以在命令行和应用中运行，用来判断是否批准贷款、登录时是否需要额外验证，或是否允许智能体动用预算。

[安装 CLI](#安装-cli) · [首次决策](#运行第一次决策) · [CLI 测试用例](#在终端体验-codel) · [策略回测](../cli/backtesting-zh.md) · [Web 体验](#体验-codel-playground) · [插件](#用-codel-修改-drools-规则) · [文档](../README.md) · [语言规范](../../spec/README.md) · [English](../../README.md)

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

两种方式任选其一。想体验当前仓库的示例和 Playground，建议[从 GitHub 源码安装](#从-github-源码安装)。如果只想运行策略，可以[安装预编译二进制](#安装预编译二进制)，无需 Rust 工具链。下面两种方式默认都将 `codel` 安装到 `~/.corint/bin`。

### 从 GitHub 源码安装

在 macOS 或 Linux 上准备好 Git、[稳定版 Rust 和 Cargo](https://rustup.rs/)、C 编译器和链接器。macOS 可运行 `xcode-select --install` 安装命令行工具。Debian 或 Ubuntu 可安装 `git` 和 `build-essential`。首次构建需要联网从 crates.io 下载依赖。

```sh
git clone https://github.com/corintai/Codel.git
cd Codel
cargo install --locked --path packages/codel-cli --root "$HOME/.corint"
export PATH="$HOME/.corint/bin:$PATH"
codel --version
```

保留仓库目录即可运行[终端示例](#在终端体验-codel)。原生 CLI 和[Playground](#体验-codel-playground) 无需 Python 或 Node.js。

默认安装标准版，内置 SQLite 和 HTTP/HTTPS。在 Cargo 安装命令后加上 `--features all-connectors` 可安装含全部 15 个可选连接器的完整版，也可以用 `--features postgres,redis` 自定义构建。

运行 `codel --version` 可查看版本号和构建类型（Standard、Full 或 Custom）。用 `codel version` 查看构建编号，用 `codel version --json` 获取可供脚本读取的元数据，用 `codel capabilities` 查看[已编译的连接器](../runtime/connectors.md#build-selection)。

### 安装预编译二进制

[安装脚本](../../scripts/install.sh)支持 macOS 和使用 glibc 的 Linux，适用于 x64 和 ARM64。需要 Bash、`curl`、`tar`、`awk`，以及 `sha256sum` 或 `shasum`。脚本会从 [GitHub Releases](https://github.com/corintai/Codel/releases/latest) 下载与系统和处理器匹配的压缩包，核对 SHA-256 校验和后安装可执行文件。

```sh
curl -fsSL https://corint.ai/codel/install | bash
export PATH="$HOME/.corint/bin:$PATH"
codel --version
```

也可以运行 `brew install corintai/tap/codel` 或 `npm install -g @corint/codel-cli`（需要 Node.js 18 或更高版本）。如需查看脚本、指定版本、更改安装目录或手动安装压缩包，请参阅[安装指南](../cli/README.md#installation)。

### 选择标准版或完整版

独立安装脚本默认安装**标准版**。如需直接安装**完整版**，请在 [GitHub Releases](https://github.com/corintai/Codel/releases) 中选择所需版本，使用发布说明里的完整版安装命令。安装后，运行以下命令查看可用连接器并体验内置示例。

```sh
codel capabilities
codel playground --examples
```

| 版本 | Playground 实时模拟 | 压缩包文件名后缀 |
| --- | --- | --- |
| 标准版 | 80 个本地用例，支持 SQLite 和 HTTP/HTTPS | `-arm64.tar.gz` 或 `-x64.tar.gz` |
| 完整版 | 全部 118 个用例，其中 38 个需要 Docker | `-arm64-full.tar.gz` 或 `-x64-full.tar.gz` |

两个版本均可在没有 Docker 的情况下回放全部 118 个用例。如果已经用独立安装包安装，先停止 Playground，再按需选择一条命令。

```sh
codel upgrade --full       # 启用全部 15 个可选连接器
codel upgrade --standard   # 切回体积较小的标准版
codel upgrade --rollback   # 离线恢复上一个可执行文件
```

切换时版本号不变，常规升级会保留当前类型。如需与 Homebrew 或 npm 安装的 CLI 并存，在完整版安装命令末尾加上 `--prefix "$HOME/.codel-full"`，然后运行 `"$HOME/.codel-full/bin/codel" playground --examples`。详见[升级选项](../cli/README.md#upgrade)。

### 验证安装

使用上面任一组安装命令后，将其中的 `export PATH` 一行加入 shell 配置文件（如 `~/.zshrc` 或 `~/.bashrc`），新开的终端就能找到 `codel`。运行 `command -v codel` 可确认实际使用的程序路径。CLI 安装后即可使用，无需手动启动服务。

## 运行第一次决策

两种安装方式都自带入门策略。在尚无 `demo/` 子目录的工作目录中，创建示例并运行测试。这个例子无需克隆仓库、配置数据库或提供凭据。

```sh
mkdir demo && cd demo
codel init
codel test                            # {"outcome":"REVIEW"}
codel execute                         # {"outcome":"REVIEW"}
printf '%s\n' '{"amount":99}' > small.json
codel execute --facts small.json      # {"outcome":"APPROVE"}
```

`codel init` 会生成策略、输入字段定义、示例请求和预期结果。`codel test` 会将 `request.json` 的决策结果与 `expected.json` 中的预期结果进行比较。示例金额为 100，刚好达到 `registry.yaml` 中触发人工复核的门槛。

```yaml
decision:
  - when: facts.amount >= 100
    results: {outcome: REVIEW}
  - default: true
    results: {outcome: APPROVE}
```

在 `demo/` 中运行以下命令，查看并[回放](../sdk/engine.md#replaying-an-execution)原始决策。回放时会复用已记录的响应，无需再次调用外部服务。

```sh
codel explain --record review.json
codel replay --record review.json
```

试着把 `registry.yaml` 中的 `>= 100` 改成 `> 100`，再运行 `codel test`。测试会发现，金额恰好为 100 时，决策结果发生了变化。将条件恢复为 `>= 100`，然后运行 `cd ..` 返回上一级目录。

`registry.yaml` 文件开头的 `codel: "0.1"` 指定了[语言版本](../../spec/versions.json)，它与 [CLI 和 SDK 的发布版本](../../version.json)相互独立。

## 在终端体验 Codel

### 获取示例文件

交互式终端脚本在仓库中。从源码安装的用户直接回到已有的 `Codel` 目录即可。如果安装的是预编译二进制，且还没有仓库，请用 Git 获取示例。

```sh
git clone https://github.com/corintai/Codel.git
cd Codel
```

### 运行测试用例

[交互式示例](quickstart.md#steps)需要 Bash 和 Python 3.11 或更高版本。在仓库根目录运行以下命令，使用已安装的 CLI。

```sh
./quickstart.sh --cli codel
```

连续按两次回车，进入 **Credit Risk → Loan affordability check**（信用风险 → 贷款还款能力评估）。输入 **3**，查看月供 $2,001 为何触发 `REVIEW`（人工复核）。按 **t** 查看执行轨迹，或按 **e** 选择 `installment`，将月供改为 `2000`，结果就会变成 `APPROVE`（通过）。按 **q** 退出。

也可以跳过菜单，按顺序运行到第 3 个用例。

```sh
./quickstart.sh --cli codel -p risk --group underwrite --case above-40-percent
```

脚本会依次运行前面的用例和指定用例。去掉 `--case` 可运行整个场景。如果已安装的 CLI 版本较旧，无法运行当前示例，请按[源码安装](#从-github-源码安装)一节准备构建环境，去掉 `--cli codel`，让脚本从当前仓库构建 CLI。

| 业务问题 | 命令 |
|---|---|
| 申请人每月能承担多少还款额？ | `./quickstart.sh --cli codel -p risk --group underwrite` |
| 剩余可退款金额只有 600，还能退 601 吗？ | `./quickstart.sh --cli codel -p fraud --group refund` |
| 这台设备可以导出客户数据吗？ | `./quickstart.sh --cli codel -p security --group export_data` |
| 智能体可以预留第三次调用的额度吗？ | `./quickstart.sh --cli codel -p agent-governance --group quota` |

入门脚本使用合成数据，只展示策略返回的动作，不会实际发送动作请求。运行 `./quickstart.sh --cli codel --all` 可执行 80 个本地用例，无需 Docker。使用完整版并安装 Docker 和 `psql` 后，运行 `./quickstart.sh --cli codel --all --docker` 可执行全部 118 个用例。[数据库测试指南](quickstart.md#test-database-configuration)介绍了环境配置和自动清理流程。

## 体验 Codel Playground

原生 CLI 已内置网页、Rust 服务端和 118 个示例用例。在任意目录运行以下命令即可体验内置示例。

```sh
codel playground --examples
```

服务默认监听 `127.0.0.1:3220`。如果 3220 已被占用，CLI 会自动选择一个空闲端口。也可以用 `codel playground --examples --port 4180` 指定端口。如果浏览器没有自动打开，请使用终端打印的完整地址，不要分享这个会话链接。界面默认为英文，可在语言菜单中选择**简体中文**。按 Ctrl+C 停止服务。如果当前发行版尚不支持此命令，请[从 GitHub 源码安装](#从-github-源码安装)。

### 选择策略

在单策略目录或同时包含 `policies/` 和 `config/` 的仓库里运行 `codel playground`，即可打开自己的项目。在空目录中启动会打开内置示例。要打开[入门策略](#运行第一次决策)，在 `demo/` 的上一级目录运行 `codel playground -p demo` 即可。

如果想修改内置示例，可以先将它们导出到新目录或空目录，再按仓库方式打开副本。

```sh
codel playground --export-examples my-lab
codel playground --repo my-lab
```

[本地项目](../cli/README.md#offline-playground)（包括导出的示例副本）默认离线运行。在浏览器里编辑策略不会改动源文件。如需将可信项目连接到测试服务，请先阅读[实时执行配置](../cli/README.md#live-playground)。

### 实时模拟与回放

内置示例默认使用新的合成数据进行实时模拟。Playground 按场景自动选择运行环境。80 个用例可直接点击**本地运行**，无需克隆仓库或安装 Python、Node.js、Docker。其余 38 个用例需要外部连接器和 Docker 才能实时运行。仅选择用例不会下载软件或启动容器。

在标准版中点击**升级后运行**，确认安装位置后选择**升级并运行**。Playground 会安装完整版，自动重连并继续执行已编辑的请求。取消后可在标准版中回放用例。升级提示仅适用于内置示例，两个版本均可回放全部 118 个用例。

点击**回放用例**可使用录制的时间和资源响应，无需启动服务。修改请求或策略后，点击**用记录试算**可使用录制的响应验证改动。在**运行历史**中点击**回放**可使用当时保存的请求和策略草稿。回放不会投递动作。如需为整个会话禁用实时模拟，请运行 `codel playground --examples --offline`。

### 为什么月供多 $1 就会触发复核

1. 选择**信用风险 → 贷款还款能力评估 → 低负债率**。点击书本图标打开**场景指南**。假设申请人月收入为 $10,000，每月还需偿还其他贷款 $2,000。
2. 将 `installment` 设为 `2000`，点击**本地运行**。每月还款总额恰好占收入的 40%，**概览**显示 `APPROVE`（通过）。
3. 将 `installment` 改为 `2001`，再次运行。打开**对比**查看变化，再从**执行轨迹**点击第 4 条决策，在策略抽屉中查看严格大于 40% 的判断。此时结果为 `REVIEW`（人工复核）。
4. 打开**假设分析**，选择 `facts.installment` 并输入 `4000`。还款占比达到 60%，预览结果为 `DECLINE`（拒绝）。点击**探测临界值**可在指定范围内试算，期间不会投递动作。点击**应用到编辑器**可将修改写回请求。

**本次请求**展示这次运行的输入，**原始响应**可复制 CLI 返回的结果。点击**概览**中的动作名称，可跳转到**动作**查看参数和投递状态。要试改策略，从**执行轨迹**打开决策行，选择**编辑**，修改后点击**试运行**。变更只作用于临时副本。点击**验证全部**可检查当前场景的所有用例。

### 保存测试用例或回放一次运行

- 在**对比**中或完成**假设分析**预览后，点击**导出测试用例**。**基础校验**检查决策结论、输出字段和必需动作，**严格校验**核对完整决策、规则事件和资源调用。下载 ZIP 后，按包内 `README.md` 的说明离线校验或按顺序回放。
- 选择**获取代码 → 下载示例项目**，获得包含策略、请求、已记录的响应及 CLI、Python 和 TypeScript 示例的[离线回放项目](playground-export.md#中文说明)。在**运行历史**中选择**当前标签页保留**，刷新后仍可查看最近的运行和测试数据。

### 使用 Docker 体验外部服务

在完整版中选择带 Docker 标记的用例，点击**用 Docker 运行**。仅选择用例不会启动容器。点击**全部回放**可以使用录制数据验证整个 Docker 场景。安装 Docker CLI 并启动本机 Docker 引擎。在 macOS 上，Playground 也可以按需启动 Colima。CLI 会初始化各个容器并显示运行状态，无需在宿主机安装数据库客户端。

打开**资源管理**查看资源并修改测试数据。搜索 **Redis** 可体验设备风险评分，搜索 **ClickHouse** 可统计近期退款申请。选择**项目进度发给外部收件人**，点击**测试本地投递**，再打开**动作**，查看从临时 Kafka 实例回读的消息。

默认启用**标签页内复用**。点击**结束会话**或会话空闲十分钟后，容器会被清理。若想每次运行后立即移除容器，选择**运行后清理**。更多示例请参阅 [Playground 指南](quickstart.md#codel-playground)。

### 开发 Playground

修改 Playground 本身需要 Node.js 22.13 或更高版本、npm、稳定版 Rust 和 Cargo。在仓库根目录运行以下命令。首次开发或依赖锁文件变化时执行第一条，日常启动只需第二条。

```sh
npm --prefix web ci
npm --prefix web run dev
```

Vite 使用 3200 或下一个可用端口打开内置示例。开发命令会自动编译 Rust 后端，并在另一个空闲端口启动它。修改 React 组件或 CSS 后，浏览器会自动更新。保存 Rust 代码会触发重新编译，成功后页面自动刷新。无需重新安装全局 CLI。更新内置示例和在重启前保存运行记录的方法见[开发指南](quickstart.md#develop-the-playground)。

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

参阅 [Python、TypeScript 和 Rust 示例](../sdk/README.md)，或查看 [Java](../sdk/java.md) 和 [Go](../sdk/go.md) SDK。

策略需要访问外部服务时，可以从文件或内存文档[加载资源配置](../sdk/README.md#resource-configuration)。Python 的 `Policy` 和 `Engine` 接受 `resources=path`，Rust 使用 `ResourceConfig::from_file(path)?`。

## 与智能体一起审查策略变更

修改[信用额度使用率规则](../../examples/policies/risk/rules/high-utilization.yaml)之前，智能体可以先检查哪些决策依赖这条规则。在仓库根目录运行以下命令，从当前源码构建 CLI 并使用[智能体工具](../cli/agent-tools.md)。

```sh
cargo build --locked -p codel-cli
target/debug/codel impact --offline -p examples/policies/risk rule.high_utilization
```

结果会列出 `repayment_risk` 规则集和 `credit_scoring` 流程。信用额度使用率达到 80% 时，这条规则会加 35 分。[示例申请人](../../examples/test/risk/credit-scoring/request.json)有两次逾期还款记录，总分为 80，审批结果为 `DECLINE`。当使用率降至 79.99% 时，总分降至 45，审批结果变为 `REVIEW`。可以用已记录的请求进行回测，比较调整阈值前后的决策结果。

智能体可以直接读取[风控资源配置](../../examples/config/risk/resources.yaml)，离线检查策略引用。引擎在内存中生成 Catalog。需要共享或比较公开契约时，再执行最后一条命令导出 JSON 快照。`--resources` 接受资源配置文件，不能传入导出的 JSON 快照。Playground 回放包会自动携带所需的契约。

`execute` 和 `explain` 也使用 `--resources FILE`，默认可访问配置中的实际服务。加上 `--offline` 或指定 `--fixture` 后，只在本地校验资源契约，不连接外部服务。

```sh
resources=examples/config/risk/resources.yaml
target/debug/codel compile --offline -p examples/policies/risk --resources "$resources"
target/debug/codel catalog export --offline --resources "$resources" --output risk-snapshot.json
```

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
| 2026-12-28 | 添加独立的策略回测指南链接。 |
| 2026-12-27 | 补充 CLI 离线启动、示例导出和自有策略加载方式。 |
| 2026-12-26 | 补充 Codel Playground 的贷款审批试算、策略调试、用例导出、离线回放和容器复用说明。 |
| 2026-12-25 | 同步本地策略模拟器的启动命令和试用示例。 |
| 2026-12-24 | 将性能与确定性合并为“高效执行”，紧接着介绍插件扩展机制，突出六项核心特点。 |
| 2026-12-23 | 同步策略插件特性、Drools 双向转换演示和插件使用与开发指南。 |
| 2026-12-22 | 更新默认安装目录与自定义路径用法。 |
| 2026-12-22 | 首次决策和 SDK 示例共用 CLI 生成的入门策略。 |
| 2026-12-22 | 同步英文 README 的章节、示例和链接，按六大核心特点介绍 Codel。 |
| 2026-12-22 | 将首页的中文说明移至独立指南。 |
-->
