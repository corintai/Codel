# 分期接入回测，先替换 Cognition 的固定指标

> 历史提案。当前支持独立 Record、补充历史观测和独立 Event 回测。连续 State 尚未实现。运行命令见[回测指南](../../cli/backtesting.md)。

**Tasker 独立提案** · [五案比较](comparison.md) · [共同设计背景](../../domains/backtesting/design.md)

## 第一次交付解决什么问题

Cognition 的 `EvaluateStrategy.backtest` 目前只统计 JSON 数组的长度。即使传入非数组，样本数为 0，仍可能成功返回固定的通过率、坏账率和捕获率。第一步让调用者拿到可信的比较计数。业务指标等到有逐笔决策和符合要求的标签再算。

[原提案](../../domains/backtesting/design.md)第一期就提供逐笔决策、覆盖率和六份产物。这里增加一个过渡期 T0，直接复用 [`diff --records`](../../cli/backtesting.md#compare-historical-records-offline)。Cognition 可以先接入，代价是需要支持两套参数、报告和降级逻辑。当前 [`history::compare`](../../../packages/codel-cli/src/history.rs) 只保留前 100 个变化样本，T0 无法按请求归因。

| 项目 | 本方案的职责 |
|---|---|
| Codel | T0 沿用现有命令。后续复用[线上执行引擎](../../architecture.md#compilation-and-execution)编译校验、回放和计算差异，无语言变更 |
| Corint Cognition | 准备数据、生成候选、下发任务、保存评估记录、关联标签、计算业务指标、分析风险与收益、组织审批和上线 |
| Corint Decision | 部署、在线决策和留存记录。提供授权导出，离线任务不能回调生产服务 |

## 先约定任务和能力

Cognition 为每次尝试保存一份任务记录。以下示例用于带旧版反馈的历史文件。

```json
{"schema_version":1,"evaluation_id":"backtest-1","executor":"diff-report-v0","mode":"independent","labels":"embedded-legacy","capabilities":["strict-replay"]}
```

T0 只转发现有报告对 `feedback` 的统计。无反馈时标记 `labels: none`。T1 改用 `executor: codel-backtest`，增加 `per-row` 能力，标签独立存放。任务记录的版本与结果文件的版本分别管理。未实现的指标用 `null` 配合 `metrics_status`，让调用方区分未计算和零。

## T0　先交付真实比较计数

在相邻仓库 `corint-cognition/packages/runtime-tools-modeling/src/evaluate_strategy.rs` 扩展输入和工具描述，解析出候选目录 `policy_dir` 和基线目录 `baseline_dir`。已有的 `file_path` 必须指向导出的 Record、Record 数组或记录目录。普通业务表需要另行准备。缺少条件时返回 `unavailable` 和 `success=false`。

Cognition 创建新的评估目录，报告路径放在历史输入目录之外。两个命令的 `--policy` 方向相反，适配器按角色传参。

```sh
codel diff --policy "$baseline_dir" --against "$policy_dir" \
  --records "$file_path" --report "$run_root/$evaluation_id/impact.json"
```

退出码 0 且报告有效时，取 `cases` 为样本数，复制 `comparable`、`incomparable`、`changed` 和 `unchanged`。三项业务比率均为 `null`，`metrics_status=not_computed`，`promotion_ready=false`。本期无进度流。明确的用户取消记为取消，其他运行失败记为失败，均不消费残留报告。

**验收与回退**　同一输入运行两次，四个计数相同。空数组必须失败。停用适配器后返回不可用，不能恢复固定比率。

## T1　独立记录逐笔比较

仅支持 `record`、`independent` 和双策略，拒绝事件行及初始快照。Cognition 将原始记录包在带稳定 ID 的 JSONL 行中。

```sh
codel backtest --policy ./candidate --baseline ./baseline \
  --dataset ./records.jsonl --mode independent --output ./results --progress jsonl
```

用记录内的求值时间和限制严格回放基线，`E_REPLAY` 终止整次运行。无 trace 的记录验真后离线补跑，核对结果及观测。为候选开启追踪，逐笔保留双方决策、路径、命中和错误。按序匹配 State 读取和提交响应，逐笔丢弃影响。

按原提案输出 `summary.json`、`decisions.jsonl`、`transitions.json`、`errors.jsonl`、`manifest.json`。**本方案的临时差异**是 `coverage.json` 仅含 `schema_version: 1` 和 `status: unsupported`。只允许明确支持该预览格式的消费者使用，任务能力中不声明覆盖率。要求完整 v1 的消费者必须拒绝此预览。

stderr 发送 JSONL 进度，阶段为 `validate`、`evaluate`、`publish`。退出码 0、1、2、130 分别表示完成、运行失败、用法错误和取消。Cognition 在成功退出并核验完成清单、哈希及行数后，关联 `evaluation_id` 和 `run_id`。发布前取消不得留下结果目录。

**验收与回退**　超过 100 条变化时，逐笔行数等于总数，比较计数与旧命令一致。独立模式阻断数为零。回退只接受符合 T0 条件的新任务，标明仅提供摘要，不能把失败的逐笔任务改报为成功。

## T2　支持事件和历史资源

增加 `event` 数据集及单策略运行。两侧按完整调用顺序匹配观测。历史观测要有来源、版本和 `available_at`，模拟观测使用 `source: mock` 和 `source_id`。禁止加载在线连接器。晚于[求值截止时间](../../../spec/0.1/feature.md#evaluation-time)的证据以 `E_DATASET` 拒绝。缺少调用证据只排除该行，保留 `E_INCOMPARABLE`。单策略运行的比较字段为 `null`，转移表为空。

**验收与回退**　用[定价示例](../../domains/backtesting/design.md#dataset-contract)的两笔询价。24 个月从 650 变为 675 个基点，12 个月保持 550。两笔都是 `APPROVE`，故 `changed=1`、`outcome_changed=0`。另构造一条带未来观测的事件，验证求值前拒绝发布。回退后只接受 T1 支持的任务。

本期起 Cognition 按 ID 关联标签。比较收益时从可比较样本中选择符合指标定义且标签成熟的记录，列明各项分母和排除量。证据不足返回 `insufficient_evidence`，不自动批准上线。

## T3　连续 State 和完整覆盖率

`continuous` 仅接受事件，要求 `--initial-state FILE` 或显式 `empty`。同一快照派生两个私有存储，按时间非递减、同秒按文件顺序执行。按[提交规则](../../../spec/0.1/state.md#commit-and-retries)只推进成功的一侧。缺证据当笔为 `missing`，该侧后续为 `blocked`，另一侧继续。提交结果不确定则终止。退出时丢弃存储。

所有模式都提供完整 `coverage.json`，按策略分别统计目标总数、覆盖数、未覆盖项及规则命中数。为完整格式声明相应能力。

**验收与回退**　同一键连续三次递增，基线在计数 3 拒绝，候选在计数 2 拒绝。连续模式只有第二笔结论不同。独立模式每笔都提供相同的初始缺失证据和提交成功响应，两侧每次都看到 1。回退后撤下连续模式和完整覆盖率能力，保留已完成的结果及其原始版本。
