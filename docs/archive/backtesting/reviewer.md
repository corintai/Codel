# 证据不完整时，哪些回测结论仍可使用

> 历史提案。当前支持独立 Record、补充历史观测和独立 Event 回测。连续 State 尚未实现。运行命令见[回测指南](../../cli/backtesting.md)。

**Reviewer 独立提案** · [五案比较](comparison.md) · [共同设计背景](../../domains/backtesting/design.md)

一次回测可以正常完成，同时缺少足够的证据支持上线。建议 Codel 按请求记录证据和失败范围，Cognition 分别判断能否比较、能否报告业务收益、能否提交上线审批。

相对[原提案](../../domains/backtesting/design.md)，本方案有三项变化。按来源区分证据，明确固定事件流的局限，并在能证明隔离的情况下缩小连续 State 的阻断范围。

## 用反例确定执行规则

| 反例 | Codel 的处理 | 避免的错误结论 |
|---|---|---|
| 请求在 1000 秒发出，事件发生于 950 秒，数据在 1050 秒才入库 | `event` 明确指定 UTC 秒级 `as_of`。历史观测的 `available_at` 晚于它，预检报 `E_DATASET`。保留引擎的 [`E_AS_OF_UNAVAILABLE`](../../../spec/0.1/feature.md#evaluation-time) | 事后补录的数据不能提高历史识别率 |
| 候选新增一个允许超时降级的 Service，数据集没有该调用 | 缺失调用记 `missing` 和 `E_INCOMPARABLE`，保留失败前路径、消费索引及脱敏调用指纹。录制的真实超时则按策略处理 | 没有观测不能被当作发生过超时 |
| 基线修订号不符或录制的响应未用完 | 对原始 [Record](../../../packages/codel-engine/src/lib.rs) 先做[严格回放](../../../packages/codel-sdk-rust/src/lib.rs)，任一 `E_REPLAY` 中止整批。原记录无追踪时先验真，再离线补跑并核对观测与结果 | 不能在无法复现的基线上报告改进 |
| 候选第二次拒绝后，数据里仍有该用户第三次请求 | 连续运行写入 `open_loop_warning: true`，注明固定了外部事件流和观测 | 历史回放无法预测用户在拒绝后的实际行为 |

每侧先编译并锁定快照，复用[生产求值引擎](../../../packages/codel-engine/src/lib.rs)。记录行沿用原时间及限制。事件行提供 `facts`、时间和有序观测，观测注明 `historical` 或 `mock` 及 `source_id`。按调用类型、资源 ID、绑定、声明、类型化参数和时间顺序精确匹配，可跳过未走分支。禁止发现实时绑定、联系外部服务或执行动作。语言规则保持不变。

建议在 `summary.json` 和 `manifest.json` 增加 `evidence_tier`。

| 取值 | 判定与限制 |
|---|---|
| `strict_record` | 基线通过严格回放。候选仍是模拟。回放一致只证明可复现，生产来源要由 Cognition 核实导出记录 |
| `historical_event` | 事件只使用经时间校验的历史证据。没有外部观测时也需核实 facts 的来源和时间 |
| `synthetic_mixed` | 事件数据含任何 mock。保守地对整批标记，另存实际使用的观测索引，以便区分未触达的模拟调用 |

## 连续演算时按键阻断

`independent` 逐笔匹配 State 读取与提交证据，用完即弃，可有界并行。`continuous` 仅接受事件和显式初始状态，拒绝行内 State 观测。校验两侧声明兼容后，分别维护私有存储。按 `as_of` 非递减、同秒按输入顺序执行。每侧只按[引擎确认的提交](../../../spec/0.1/state.md#commit-and-retries)推进。已知未提交的执行错误不改变存储，不能回滚另一侧。提交结果不明则终止运行。

若一次缺证据就阻断整侧后续请求，其他用户的样本也会丢失。本案改为按 `(provider, state_id, typed_key)` 记录最早的阻断请求。安全实现至少要满足以下条件。

1. 用[声明](../../../spec/0.1/state.md#declaration)和当前 facts 保守枚举所有可能读取、写入的地址，含缺失调用后的分支。不能仅看已经发出的调用。
2. 缺证据当笔标 `missing`，将所有可能写入的地址标为不确定。后续请求可能访问不确定地址时标 `blocked`，记录 `blocked_by`，并将这种不确定性传播到该请求可能写入的其他地址。
3. 无法证明地址范围时回退到整侧阻断。另一侧继续。清单记录所用阻断策略，比较不同运行时必须核对该策略。

收益是保留可证明独立的样本。代价包括额外的地址索引、跨键依赖分析和测试成本。若请求可能从 A 读、向 B 写，下一笔只读 B 也必须阻断。漏掉这条传播关系会高估可比较数。

## 逐笔输出与计数

```sh
codel backtest --policy ./candidate --baseline ./baseline \
  --dataset ./events.jsonl --mode continuous --initial-state empty \
  --output ./results --progress jsonl
```

各文件及 JSONL 行带 `schema_version: 1`。从现有 [`diff --records`](../../../packages/codel-cli/src/history.rs) 的聚合报告扩展到以下产物。

- `decisions.jsonl` 保存全部 ID、两侧决策、路径、命中和证据索引。`errors.jsonl` 保留每个失败侧的诊断，不能用错误行数充当排除请求数。
- `coverage.json` 按各自的[编译目标](../../../packages/codel-cli/src/tools.rs)计数。执行但未命中也算覆盖，跳过不计。规则的实际命中另计。
- `summary.json` 对双策略按错误、缺失、阻断顺序归类排除的请求。`transitions.json` 仅含双侧成功的配对。核对 `total = comparable + error + missing + blocked` 和 `comparable = changed + unchanged = sum(pairs.count)`。完整决策比较包含 `outcome`、`actions`、`reasons` 和 `set`，路径变化另计。
- 最后生成 `manifest.json`，记录构建、策略、输入摘要和五份文件的 SHA-256。临时目录原子发布。进度走 stderr。退出码 0 表示完成，1 表示任务失败，2 表示参数错误，130 表示发布前取消。取消时清理临时结果。

## Cognition 可使用的结论

Corint Decision 只承担生产部署、在线执行、留存和授权导出。Cognition 准备数据、生成候选并调度任务，用结果核验替换 `EvaluateStrategy.backtest` 的固定指标。以下是拟议的报告规则，阈值由 Cognition 依据业务场景预先配置。

| 条件 | 可使用的结果 | 必须暂缓的结论 |
|---|---|---|
| 退出失败、缺清单、版本不支持或校验和失配 | 失败诊断 | 所有正式评估 |
| 已完成但可比较数为零 | 排除清单、单侧执行诊断 | 策略优劣及收益差异 |
| 含模拟证据、排除率超限、候选错误增加、兼容性待核实或新增关键分支未覆盖 | 探索性分析和补充数据请求 | 上线推荐与总体改善声明 |
| 成熟标签比例未达标，或变化样本缺标签比例超过预设上限 | 决策迁移、字段和命中差异 | 依赖缺失标签的风险和收益结论 |
| 上述检查均通过 | 附样本范围、分母、排除原因和固定事件流假设的评估报告，可提交审批 | 不得据此自动上线或宣称真实因果收益 |

## 四笔验收

同一用户每命中一次加一，初始为空，基线满 3 次拒绝，候选满 2 次拒绝。候选在金额超过 500 时需要额外查询，缺少响应就无法确定是否写入。假定只涉及该用户的一个计数键，外部证据除该调用外都完整。

| ID | 用户与金额 | 基线 | 候选 |
|---|---|---|---|
| r1 | u1，100 | 1，REVIEW | 1，REVIEW |
| r2 | u1，900 | 2，REVIEW | missing，缺额外查询证据 |
| r3 | u1，100 | 3，DECLINE | blocked，指回 r2 |
| r4 | u2，100 | 1，REVIEW | 1，REVIEW |

按键阻断时可比较 2 笔，缺失 1 笔，阻断 1 笔。若按整侧阻断，r4 也会被排除，可比较仅 1 笔。假设 Cognition 将排除率上限设为 1%，两种方式均不能给出上线推荐。
