# Codel 回测架构选型

> 历史提案。当前支持独立 Record、补充历史观测和独立 Event 回测。连续 State 尚未实现。运行命令见[回测指南](../../cli/backtesting.md)。

本文保留选型过程。实现和验收以 [v1 最终设计](../../domains/backtesting/design.md)及其[验收标准](../../domains/backtesting/acceptance.md#acceptance-criteria)为准。

**建议首版采用 Architect 的严格回放方案，结合 Reviewer 的流式处理和逐笔诊断。** 两案都将批量执行放进 Rust SDK，复用生产 Engine。真正影响回测结论的是两件事。候选多查了一项资源，允许用什么数据回答？如果缺失的响应可能改变 State，后续哪些请求仍然可信？

本文记录 2026-12-17 的两份独立建议与综合取舍，保留[早期五案比较](comparison.md)供参考。当时已实现 [P1 独立 Record 回测](../../cli/backtesting.md#backtest-independent-records)，也可继续使用 [`diff --records`](../../cli/backtesting.md#compare-historical-records-offline) 查看抽样报告。事件回测和连续演算仍为设计提案。

## 从生产记录到回测输入

```text
Codel 生成 Record → Decision 归档、授权导出 → Cognition 去重、分组、冻结输入
                           ↓
                    codel backtest → Rust SDK → Codel Engine
                           ↓
                    六份结果文件 → Cognition 核验、关联标签、分析和审批
```

Codel 在一次求值中生成原始 Record，离线时负责执行和比较。Decision 负责部署、在线服务、持久化和实际提交确认。Cognition 管理策略生成、任务、指标与上线审批。离线进程无需连接另外两个服务。下文将两案的字段名统一到[回测提案的输入格式](../../domains/backtesting/design.md#dataset-contract)，不修改语言。

**评审后的取舍。** 首版沿用现有 Record，可附带 RuntimeRecord 中的运行时证据。严格回放成功只说明能复现这份记录，测试夹具也能通过。生产分析须[核对受保护的原始归档](../../domains/backtesting/design.md#importing-production-history)，按基线版本和生产引擎构建分组，分别披露提交回测前排除的请求和回测中不可比的请求。

- **有完整记录时**，Decision 的 `crates/corint-decision-server/src/journal.rs` 仅在 `export_replay` 开启且消费者获准时导出私有 `input_evidence`。Cognition 在同一租户内按 `idempotency_key` 去重，发现同一身份的事件或证据冲突时停止导入。按基线 revision 分批，以 `event.request_id` 作为批内 ID。核对事件与 [Record](../../../packages/codel-engine/src/lib.rs) 的版本和结果。常规导出事件或业务响应不足以还原 Record。
- **只有事件时**，Cognition 准备 `facts`、UTC 秒级 `as_of` 和有序观测。历史数据须注明来源和可用时间，拒绝晚于求值时点的证据。模拟响应显式标为 `mock`。标签单独保存。缺少真实历史时只能报告模拟结果，禁止把模拟值写回原始记录。

## 方案 A · Architect 用冻结证据驱动回放

在 `codel-sdk-rust` 增加 `backtest::run(plan, rows, sink, progress, cancel) -> RunSummary`。宿主传入已验证的行流、输出接口、进度回调和取消令牌。CLI 负责文件和进程信号，嵌入方可以替换输出接口。

```text
Plan + Dataset → Runner → 基线 replay   → Comparator → Sink
                        → 候选 simulate ↗
事件模拟时，Runner 为每侧创建 OfflineProvider，经 record_with 求值。
```

1. **固定运行计划。** 两侧各编译一次，固定策略、导入、输入契约、执行预算和引擎构建。流式预检数据集并冻结输入字节。重复 ID、格式错误或非法时序终止任务。[现有 SDK](../../../packages/codel-sdk-rust/src/lib.rs) 的 `execute_batch` 只有一个 `as_of`，无法表达逐笔历史时间。
2. **严格回放。** 基线先按原记录执行 `Policy::replay`。修订号、观测顺序或结果不一致，报 `E_REPLAY` 并终止。未录制追踪时，验真后用相同观测补跑，核对结果和观测。候选开启追踪，依次匹配剩余观测中首个完全相等的 `Call`，可跳过未走的分支，不能重排或复用响应。并行组按声明顺序消费。新增调用缺证据则为 `E_INCOMPARABLE`。需要模拟时另开事件任务。
3. **隔离 State。** 独立回放只匹配该笔记录中的读取和提交。连续模拟从同一显式初态创建两个私有存储，按时间非递减、同秒按输入序号执行。每侧按 provider、State ID 和带类型的键检索，按[提交规则](../../../spec/0.1/state.md#commit-and-retries)检查版本并原子更新。确认未提交的失败不推进状态。原案遇到连续证据缺口或提交结果未知时终止任务。
4. **输出。** 比较器按序把逐笔结果交给 Sink。独立模式允许单笔求值失败后继续。取消或任务失败时，已写前缀只可作为显式标记的私有诊断，不能充当完成结果。

严格回放便于复核，候选新增资源会降低可比率。无追踪的基线还需额外执行一次。[现有历史比较](../../../packages/codel-cli/src/history.rs)调用的 `compare_record` 关闭了候选追踪，`simulate` 缺证据时只返回错误。需共享有序匹配器，增加能返回已消费索引、首个未匹配调用及失败前路径的内部接口。

## 方案 B · Reviewer 用隔离的模拟源扩展流式回测

把 `backtest` 作为 Rust SDK 的模块。CLI 解析参数、接收信号和指定目录，SDK 统一驱动批次、执行、统计与产物写入。以后嵌入 Rust 或经 FFI 调用可以复用同一套实现。

```text
DatasetStream → 每侧独立的 BacktestProvider → Policy::record_with
                                                ↓
ArtifactSink ← Comparator + CoverageAccumulator ← Record
```

- **输入和调度。** `DatasetStream` 逐行解析，先做[策略兼容性检查](../../../packages/codel-sdk-rust/src/catalog.rs)和模拟源准入检查。独立模式可分块并发，按序写出。连续模式在此案中叫 `sequential`，串行推进两份 `SandboxState`。执行结果提取路径后立即释放。唯一 ID 索引和 State 随数据增长，大批次需要磁盘支持。
- **观测和模拟。** 基线有原始 Record 时先严格回放。每侧使用自己的有序游标。连续模式将 State 读写路由到私有存储，其余调用优先匹配录制观测。事件模拟可增设两侧独立的只读绑定，用冻结的本地列表、模型或按历史时点查询的快照覆盖新增调用。两侧来源不同须标明。独立事件也可从逐行初始值创建一次性 State。严格历史比较禁止自动补值。
- **结果和失败。** 在 [SDK](../../../packages/codel-sdk-rust/src/lib.rs) 内通过 `record_with` 收集观测和路径。按侧提取命中与覆盖率，输出紧凑路径。原案允许逐行报告数据错误并继续，可选 `--fail-fast`。在请求及 Provider 边界检查取消，已取消的求值即使触发降级也不得发布结果或提交写入。

**主要代价**是 SDK 要承担文件协议和模拟数据源的维护。只读数据仍可能变化。[当前值映射](../../../packages/codel-connectors/src/datasource.rs)会核对实际请求时间，[文件列表](../../../packages/codel-runtime/src/local.rs)可随运行时间刷新。若支持模拟绑定，需要限制到有摘要的不可变本地快照，禁用实时源、动态刷新、墙钟缓存与网络访问。

## 差异与选型

| 决策点 | A · Architect | B · Reviewer | 建议落地方式 |
|---|---|---|---|
| SDK 与 CLI 边界 | SDK 接受行流、可替换的 Sink 和回调 | SDK 内置数据读取和文件发布 | SDK 管执行与统计，CLI 管文件格式、原子发布和信号。保持一个运行接口 |
| 候选新增调用 | 缺证据即不可比，单独准备模拟任务 | 事件任务可按侧查询受限的本地模拟源 | 首版只消费冻结观测。需要补充时由 Cognition 生成新事件集，另建运行，保留来源 |
| 数据损坏或乱序 | 整批失败 | 可保留行级错误继续，支持快速失败 | 身份、顺序、格式不可靠时整批拒绝。策略输入校验和执行异常按侧保留 |
| 连续模式缺证据 | 停止整批 | 默认记录错误继续，未明确如何隔离未知写入 | 阻断受影响一侧的后续请求，另一侧继续。存储故障或本地提交结果未知仍整批失败 |
| 汇总和错误码 | 分列成功、缺证据和执行失败，使用少量退出码 | 将数据错误另计，细分预检、数据和门禁退出码 | 固定使用[提案的统计口径](../../domains/backtesting/design.md#counting-and-exclusions)。细因用结构化错误码，业务门禁归 Cognition |
| 适用场景 | 已有完整生产记录，需要逐笔复核 | 候选频繁新增资源，需要迭代模拟 | 先验证记录可回放率，再按缺失调用的种类与频次决定是否需要本地模拟源 |

### 三个会改变数字的实现选择

**重复调用可能让首个匹配产生误判。** 同一请求两次查询完全相同，分别返回 1 和 7。基线用第二次结果审批，候选只查一次。选择哪次响应可能直接改变审批结论。[最终设计](../../domains/backtesting/design.md#repeated-calls)保留旧命令的行为，新增回测在无法区分不同响应时记为 `missing`，记录冲突索引，排除该对。响应完全相同时可按序取最早一项。同版本严格回放可按原顺序消费全部响应。

**证据缺口不能当作确定未写入。** 假设连续三笔请求的用户依次为甲、甲、乙，第 2 笔候选缺少响应，无法确定写入。方案 A 无完整报告。若方案 B 直接沿用旧值，后续可能读到错误状态。建议第 2 笔候选为 `missing`，第 3 笔候选为 `blocked`，`blocked_by` 指向第 2 笔。假设其余执行成功，基线有 3 个结果，只有 1 对可比。即使用户不同，也可能共享预算。能证明跨键读写互不影响后，才考虑[按键阻断](reviewer.md#连续演算时按键阻断)。

**比较器要与历史比较对齐。** Reviewer 建议复用 [SDK 的测试比较函数](../../../packages/codel-sdk-rust/src/lib.rs)。本地验证发现，`set.v` 从 `1` 变为 `1.0` 时，测试比较会判等，[历史比较](../../../packages/codel-cli/src/history.rs)的结构比较会判为变化。建议提取后者，保留数字表示类型、数组顺序及字段缺失与显式空值的差别。用这个例子防止两套实现给出不同变化数。

## 给 Cognition 的统一接口

建议让两种实现通过同一个命令验收，调用方无需选择内部执行方式。

```sh
codel backtest --policy ./candidate --baseline ./baseline \
  --dataset ./events.jsonl --mode independent \
  --output ./results --progress jsonl
```

注意[旧命令](../../cli/backtesting.md#compare-historical-records-offline)的 `--policy` 指基线，新命令指候选。接入测试要校验方向。用 Record 做严格比较时必须有基线。用 Event 可单跑候选，此时比较字段为 `null`，迁移为空。

沿用[六份结果文件](../../domains/backtesting/design.md#result-files)。每个 JSON 文件的根对象和每行 JSONL 带 `schema_version: 1`。`manifest.json` 记录五份数据文件的 SHA-256、构建版本、执行限制和各项输入的摘要，覆盖策略及导入、输入契约、数据集和初始状态。

1. `decisions.jsonl` 每个 ID 一行，按输入序号输出两侧结果、路径、命中、观测索引和字段差异。比较完整的 `outcome/actions/reasons/set`，包括 [Action 的顺序和全部参数](../../../spec/0.1/action.md#decision-outputs)。路径或命中变化单列。失败侧仍保留可验证的执行前缀。
2. `errors.jsonl` 每个失败侧一条。双侧失败仍只排除一个请求。`summary.json` 按 `error → missing → blocked` 优先级互斥计数。`transitions.json` 仅计双侧成功，含对角线。校验 `total = comparable + error + missing + blocked` 和 `comparable = changed + unchanged = sum(pairs.count)`。
3. `coverage.json` 分侧基于[编译目标集](../../../packages/codel-cli/src/tools.rs)统计。每侧成功请求内按目标去重，未命中的规则算执行，跳过不计，另一侧失败不影响本侧覆盖率。

观测匹配须比较调用类型、资源 ID、绑定、声明、带类型的参数和时间。两侧使用 `OrderedProvider` 或按声明顺序恢复并行组，避免响应先后改变游标。保留 `E_AS_OF_UNAVAILABLE` 和 `E_INCOMPARABLE` 的区别，两者均计入缺证据。缺口出现后禁止提交该次模拟的暂存写入，不能把降级后生成的路径计入覆盖率。

Cognition 的 `packages/runtime-tools-modeling/src/evaluate_strategy.rs` 目前只统计 JSON 数组长度，另行返回固定比率。`stop` 仅改任务记录。接入时先解析策略目录，以 `evaluation_id` 关联子进程、`run_id` 和清单。转发 stderr 的 JSONL 进度，stdout 只返回最终机器可读结果。取消应通知子进程并等待退出。

退出码约定为 0 完成、1 运行失败、2 参数错误、130 发布前取消。Codel 先写同一文件系统内的私有临时目录，最后写清单，原子重命名到新目录。发布前取消无成品，发布后迟到的取消不能撤销结果。Cognition 验证退出码、清单完成状态、版本、输入身份、哈希和行数后，再按 ID 关联标签。零可比样本只展示排除原因，不能报告变化率为零或退回固定比率。

## 用现有实现验证两案

以下结果来自工作树中的 CLI 和 Rust SDK。用临时策略副本、合成记录和内存响应进行验证，没有读取生产数据。最后一列是拟议命令的验收要求。

| 用例 | 现有实现的结果 | 两案都应做到 |
|---|---|---|
| 用[转账样例](../../../examples/test/fraud/transfer-verification/fixtures.json)中的 `manual review` 执行[审核策略](../../../examples/policies/fraud/pipelines/transfer-verification.yaml)。候选只把 `OPEN_MANUAL_REVIEW.params.probability` 的取值改成常量 0.90 | 两侧路径相同，均为 `REVIEW`。参数由 0.82 变为 0.90。将无追踪样本重复 101 次交给 `diff --records`，得到 101 笔变化、100 个样本，两侧 Action 计数相同 | 包装为 101 个不同请求 ID。逐笔保留前后参数，`changed=101`、`outcome_changed=0`。保留模型和服务的观测索引。禁止投递 Action |
| 对[并行查询](../../../tests/policies/parallel-table/registry.yaml)给定 `amount=10`、`as_of=1000`，信用查询返回 `E_TIMEOUT`，收入查询返回月收入 20000 | 原始无追踪记录通过严格回放。开启追踪的 `simulate` 和 `start → resume_batch` 产生相同 Record，均触发降级并得到 `REVIEW` | 保留已观测的失败和降级路径。补跑须核对原始观测序列与结果，禁止修改原记录 |
| 交换上述两条基线观测，或仅在候选模拟时移除信用观测 | 前者严格回放报 `E_REPLAY`，后者模拟报 `E_INCOMPARABLE` | 前者整批失败，后者保留基线并排除该对。不能把没有观测解释成超时 |

### 同样的决策变化，为什么需要两种模式

用临时 Rust 宿主驱动 SDK，四笔请求同在第 1000 秒，用户依次为 A、B、A、A。基线按用户每次加 1，累计达到 3 就 `DECLINE`，否则 `REVIEW`。先从空状态连续运行基线，录下每笔的读取和提交，得到计数 1、1、2、3。用这四份 Record 做独立比较，再让两侧从空快照各自连续运行。

| 候选改动 | 独立比较，固定每笔原始观测 | 连续模拟，各侧使用自己的写入 |
|---|---|---|
| 仅把拒绝阈值改为 2 | 4 笔可比，第 3 笔由 REVIEW 变为 DECLINE | 同样只变第 3 笔，写入值始终相同 |
| 仅把增量改为 2 | 4 笔均缺少匹配的提交响应，不能比较 | 计数为 2、2、4、6。仍然只变第 3 笔，但第 1 笔的写入已经不同 |

独立模式保留当时的历史。若错误地让每次读取都返回键不存在，第一行的变化会消失。连续模式应保留读取对应的前序写入索引。两种改动的第 3 笔都指向第 1 笔，不能指向用户 B 的第 2 笔。另记两侧可对齐的写入值是否不同，避免导出原始键值。前序索引帮助定位变化，业务归因留给 Cognition。

## 交付顺序

1. **独立 Record。** 用现有 Record 验证匹配器、追踪、六份产物及取消。无歧义的样本与旧命令逐项对账。单独验证重复调用、同策略零变化、101 笔变化、无追踪、零可比以及取消时无成功目录。生产接入另验归档和授权导出。
2. **独立 Event。** 支持单策略、历史和模拟观测。若首批数据只有事件，可先交付此入口。验证未来数据拒绝、真实超时与缺失分离、并发度变化时五份数据文件的摘要一致。Cognition 在首个可用入口替换占位指标。
3. **连续 Event。** 使用 `--mode continuous --initial-state FILE` 或显式 `empty`。拒绝行内 State 观测，校验两侧声明和起始快照。缺少生产快照时，空状态只代表冷启动假设。验证同秒顺序、提交冲突、跨侧隔离和缺证据阻断。重现某笔须从初态重跑前缀。固定事件流不能预测用户收到不同决策后的行为。

所有阶段均禁止自动发现运行时绑定、访问生产资源、投递或恢复 Action。即使策略目录含有效绑定，也要验证外部调用和生产写入均为零。进度与错误中排除原始输入和响应，决策文件按敏感数据控制访问。

## 修订记录

| 日期 | 变更 |
|---|---|
| 2026-12-17 | 标明 P1 已实现，补充 CLI 使用入口。 |
| 2026-12-17 | 补充评审后的记录归档、生产来源核验和重复调用处理，保留两案原始取舍。 |
