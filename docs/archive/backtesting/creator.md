# 从一笔决策差异追到前序写入

> 历史提案。当前支持独立 Record、补充历史观测和独立 Event 回测。连续 State 尚未实现。运行命令见[回测指南](../../cli/backtesting.md)。

**Creator 独立提案** · [五案比较](comparison.md) · [共同设计背景](../../domains/backtesting/design.md)

当 Agent 找到一笔从批准变成拒绝的请求时，如何判断分歧最早出现在哪一笔？本方案在[现有提案](../../domains/backtesting/design.md)的六个文件中增加可选的定位信息，允许 Agent 先复验一小段历史，再验证完整数据集。

## 四笔请求中的两类问题

假设同一账户的风险分达到 60 就将 `strikes` 加一，累计达到 3 次拒绝。候选 v1 把两个阈值分别改为 50 和 2。另有一个改动，金额达到 1000 时，候选会在决定是否写入之前查询 `feature.device_burst_1h`，但数据集没有相应观测。使用连续模式，从空快照开始。

| `index` / `id` | `as_of` | 关键输入 | Baseline | Candidate v1 | 行状态与线索 |
|---|---|---|---|---|---|
| `0` / `tx-01` | `1767225600` | `score=55, amount=200` | `APPROVE`（未写） | `APPROVE`（写 `strikes=1`） | `comparable`（`changed: false`，状态已分叉） |
| `1` / `tx-02` | `1767225660` | `score=65, amount=300` | `APPROVE`（写 `strikes=1`） | `DECLINE`（读 `tx-01` 增至 `2`） | `comparable`（`APPROVE -> DECLINE`） |
| `2` / `tx-03` | `1767225720` | `score=40, amount=1500` | `APPROVE` | `missing`（`E_INCOMPARABLE`） | `missing`（缺 `device_burst_1h`） |
| `3` / `tx-04` | `1767225780` | `score=40, amount=100` | `APPROVE` | `blocked`（`blocked_by: "tx-03"`） | `blocked`（写入集未知，后缀阻断） |

假定第二笔请求在两侧的 `risk` Pipeline 都经过计数步骤，第 0 条决策行拒绝，第 1 条批准。以下是 `decisions.jsonl` 中 `tx-02` 的部分字段，实际存储时每笔一行。

```json
{
  "schema_version": 1, "index": 1, "id": "tx-02", "status": "comparable",
  "baseline": {"status": "ok", "decision": {"outcome": "APPROVE"}, "state": {"reads": [{"state": "strikes", "prior_writer_index": null}], "writes": ["strikes"], "committed": true}},
  "candidate": {"status": "ok", "decision": {"outcome": "DECLINE"}, "state": {"reads": [{"state": "strikes", "prior_writer_index": 0}], "writes": ["strikes"], "committed": true}},
  "diff": {
    "changed": true, "outcome_changed": true, "fields": ["outcome"],
    "attribution": {
      "first_divergence": {"baseline": "row/risk/1", "candidate": "row/risk/0"},
      "cause_tags": ["state_carryover", "outcome_changed"],
      "causal_chain": ["tx-01", "tx-02"]
    }
  }
}
```

两侧都执行了第二笔的递增步骤，路径首次分歧出现在决策行。沿着 `prior_writer_index: 0` 回查，第一笔候选多写了一次，即使第一笔的决策完全相同。**写入历史和拒绝阈值都值得检查。** 若只改递增门槛，第二笔计数为 2，低于旧拒绝阈值 3。若只改拒绝门槛，第二笔计数为 1，仍低于新阈值 2。两项改动同时存在才会触发这次拒绝。

## 让 Agent 少读哪些数据

以下均为版本 1 的拟议可选字段。Codel 提供可验证的执行线索，业务归因由 Corint Cognition 完成。

| 文件与字段 | 如何计算 | 用途和限制 |
|---|---|---|
| `decisions.jsonl` 的 `diff.attribution.first_divergence` | 对齐两侧有序路径，取公共前缀之后各自的第一个目标。某侧已结束则该侧为 null，路径一致则整个字段为 null | 定位分支。若只改报价公式，两条路径可能完全相同，仍需看 `diff.output_fields` |
| `cause_tags` 和 `causal_chain` | 标记命中、输出、所用证据或前序写入差异。按 State 读取指回最近写入请求，长链逐跳查询 | 这些标签描述共同出现的变化，不能证明因果。只保存当前请求和直接前驱，避免长历史重复占用空间 |
| `summary.json` 的标签计数 | 每个标签在同一可比较请求内至多计一次 | 一个请求可有多个标签，各标签之和可能超过变化笔数 |
| `coverage.json` 的 `diff_impact` | 每侧按目标统计有决策变化且执行过该目标的请求数。分开计规则求值与实际命中，排除跳过项 | 方便挑选复验样本。常用规则计数自然偏高，未覆盖也不能说明规则不可达 |

## 从局部复验到全量验证

1. Cognition 校验清单后读取摘要，按标签选取代表请求。先查 `tx-02` 的双侧路径及前序写入，再查 `errors.jsonl`，从 `tx-04.blocked_by` 定位到 `tx-03` 缺失的调用。
2. 独立模式可以仅抽取相关请求。连续模式必须从相同快照重跑至目标行的**完整前缀**，不能只抽出推测相关的两行。改动可能使原先无关的写入变得相关。Cognition 单独记录切片所对应的原数据集和 ID，切片内索引重新编号。
3. 候选 v2 恢复递增阈值 60、移除无证据的特征调用、保留拒绝阈值 2。用以上四笔重跑，预期四笔均可比较，`changed=0`、`outcome_changed=0`，错误文件为空。相同输入与构建重跑两次，五份数据文件的 SHA-256 应分别相同。清单可因运行 ID 而不同。
4. 四笔中只有一次达到 60，尚未验证 v2 在连续两次高分时的行为。另测两次 65 分应在第二笔拒绝，再回到完整数据集重跑。切片结果不能代替整批报告。

## 执行约定

```sh
codel backtest --policy ./candidate --baseline ./baseline \
  --dataset ./events.jsonl --mode continuous --initial-state empty \
  --output ./results/ --progress jsonl
```

沿用[共享 Engine](../../architecture.md#compilation-and-execution)，由 SDK 执行批次。[历史比较](../../../packages/codel-cli/src/history.rs)目前只列出最多 100 个变化样本。[SDK](../../../packages/codel-sdk-rust/src/lib.rs) 需增加启用追踪的候选模拟，保留失败前的路径、命中和已消费观测索引。无需增加语言语法。

- `record` 使用原始记录的历史时间和限制，先严格重放基线，`E_REPLAY` 终止运行。只支持独立模式，读取和提交都按已录制调用匹配，逐笔丢弃影响。
- `event` 要求唯一 ID、UTC 秒级 `as_of` 和有序观测。注明历史或模拟来源及版本，拒绝 [`available_at` 晚于求值时间](../../../spec/0.1/feature.md#evaluation-time)的历史证据。两侧独立按完整调用向前匹配。真实记录的超时可触发策略降级，缺失调用记 `E_INCOMPARABLE`，保留历史不可见错误 `E_AS_OF_UNAVAILABLE`。
- 连续模式只接受事件，要求显式初始快照或空状态。两侧按时间非递减、同秒按文件顺序推进私有存储，依照[提交规则](../../../spec/0.1/state.md#commit-and-retries)执行。缺证据当笔标 `missing`，该侧后续标 `blocked`，另一侧继续。禁止实时连接、执行动作和写入生产状态。
- 六份产物使用 `schema_version: 1`。逐笔结果包含全部请求。`transitions.json` 只计双侧成功的结果，含相同结果的对角项。v1 示例预期 `total=4`、`comparable=2`、`changed=1`、`missing=1`、`blocked=1`。
- stderr 输出校验、求值、发布进度。最后写出含版本及摘要的 `manifest.json`，原子发布后 stdout 返回清单路径。退出码 0、1、2、130 分别表示完成、运行错误、参数错误和取消。发布前取消清理暂存文件。

Corint Decision 负责生产部署、决策和记录导出。Cognition 用本流程替换 `EvaluateStrategy.backtest` 的固定指标，管理任务和复验，按 ID 关联成熟标签、计算风险与收益，生成报告并组织审批上线。
