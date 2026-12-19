# 在 Rust SDK 中实现逐笔回放，由 CLI 调度批次

> 历史提案。当前支持独立 Record、补充历史观测和独立 Event 回测。连续 State 尚未实现。运行命令见[回测指南](../../cli/backtesting.md)。

**Coder 独立提案** · [五案比较](comparison.md) · [共同设计背景](../../domains/backtesting/design.md)

## 设计判断

回测最小的执行单元是一次带历史时间、Resource 证据和 State 上下文的策略求值。两个版本分别求值，再比较结果。批量调度、文件格式和统计都可以围绕这个单元构建。

沿用[现有提案](../../domains/backtesting/design.md)的输入输出契约和产品分工，建议进一步收窄 Rust SDK 的职责。SDK 提供逐笔执行、证据匹配和 State 会话，CLI 负责批量调度、统计和发布。这样可以先保持 SDK 同步接口稳定，代价是其他宿主需要自行实现调度。

不修改 Codel 语法、spec 和线上 Engine 的求值规则。

## 从现有调用路径拆分

[history.rs](../../../packages/codel-cli/src/history.rs) 的 `diff --records` 已经调用 `Policy::compare_record`，统计决策差异并保留前 100 个变化样本。但直接扩展这个循环有三个限制。

- [Rust SDK](../../../packages/codel-sdk-rust/src/lib.rs) 的 `compare_record` 关闭候选 trace，无法还原命中路径。
- `simulate` 遇到未记录调用只返回错误，丢失已经执行的部分记录。
- `execute_batch` 共用一个 `as_of`，且遇错提前返回，不适合逐笔历史回测。

拟新增以下模块，保留现有公开方法和命令行为。

| 模块 | 职责 |
|---|---|
| `codel-sdk-rust/src/offline/evidence.rs` | 从 `simulate` 抽取有序匹配器，记录消费位置和首个缺失调用 |
| `offline/session.rs` | 持有编译后的 `Policy`、执行限制和可选私有 State |
| `offline/state.rs` | 实现快照读取、版本校验和原子提交 |
| `codel-cli/src/backtest/input.rs` | 校验 JSONL、固定输入和计算摘要 |
| `backtest/runner.rs` | 双侧执行、并发窗口、取消和顺序输出 |
| `backtest/reduce.rs`、`output.rs` | 提取路径、计算差异、汇总和发布 |

## 执行模型

以下为拟议 Rust 数据结构，省略序列化标注。

```rust
enum Input {
    Record(Record),
    Event { facts: Value, as_of: i64, evidence: Vec<Evidence> },
}

struct Evidence {
    observation: Observation,
    source: Source,            // Historical | Mock
    source_id: String,
    available_at: Option<i64>,
}

struct SideResult {
    status: Status,            // Ok | Error | Missing | Blocked
    record: Option<Record>,
    used: Vec<usize>,
    diagnostic: Option<Error>,
    blocked_by: Option<String>,
}

struct Pair {
    index: u64,
    id: String,
    baseline: Option<SideResult>,
    candidate: SideResult,
}
```

每侧只编译一次，复用 `Policy` 内部的 `Arc<Program>`。独立请求共享不可变策略，每次创建新的证据游标。核心伪代码如下。

```rust
fn evaluate(session, row) -> SideResult {
    if session.blocked() { return blocked(session); }

    let tape = Tape::new(row.evidence);
    let tx = session.begin(row.index);
    let host = OrderedProvider(|call| {
        match call.kind.as_str() {
            "state" | "commit" if session.continuous() =>
                tx.call(call),
            _ => tape.next_exact(call),
        }
    });

    let rec = session.policy.record_with(
        row.facts, row.as_of, &host, row.limits, true
    );
    classify(rec, tape, tx)
}
```

复用 [SDK 的 `Policy::record_with`](../../../packages/codel-sdk-rust/src/lib.rs) 调用 [Engine 的 `execute_with`](../../../packages/codel-engine/src/lib.rs)，由 Engine 处理条件、短路、预算、缓存和写入时机。`OrderedProvider` 保证并行调用按声明顺序消费证据。同步实现容易验证，取消粒度为单次求值。若长请求影响取消延迟，可换用已有的 `Policy::start` 和 `Continuation::resume_batch`，在调用边界检查取消标志。

## 历史时间与 Resource 证据

输入采用版本化 JSONL，要求唯一 `id`，保留文件顺序。`record` 模式先用 `Policy::replay` 严格验证基线，`E_REPLAY` 终止任务。原记录未开启 trace 时，复验成功后再开启 trace 重跑，核对 observations 和 result。

`event` 模式要求显式 UTC Unix 秒 `as_of`。历史证据必须满足 `available_at <= as_of`，模拟证据标明 fixture 来源。两侧独立按完整 `Call` 相等性向前匹配，包括声明、参数、绑定和时间。保留消费索引，识别两侧证据变化。

已记录的超时或空结果交给策略处理。未记录调用标记 `E_INCOMPARABLE`，历史可见性不足保留 `E_AS_OF_UNAVAILABLE`。匹配器独立保存缺证据标记，避免 fallback 或提交错误包装掩盖原因。首次缺失后，禁止本笔再向私有存储提交。即使引擎走了降级分支，也只保留缺失点以前的有效执行路径。

CLI 只加载策略及输入契约，禁止自动发现 bindings、访问在线 Resource、派发动作或连接生产 State。

## 两种 State 隔离

**独立模式**逐笔匹配 State 读取和 commit 证据，结束即丢弃上下文。候选改变写入值时，需要对应的新提交证据。

**连续模式**仅接受 event，要求 `--initial-state FILE` 或显式 `empty`。两侧从同一快照创建私有存储，按 `(provider, state_id, typed_key)` 寻址，保存值、revision 和上次写入的请求索引。

按 `as_of` 非递减顺序串行执行，同秒按文件顺序。复用 Engine 生成的 commit 批次，先核对每个键的预期版本或缺失标记（`baseline`），再原子更新。缺证据时丢弃本笔未确认写入，阻断该侧后续请求，另一侧继续。提交结果不确定则终止任务。

首版不按用户分片，一笔请求可能同时操作多个键。独立模式使用有界线程池，连续模式最多并行两侧，优先保证可重现性。

## Agent CLI 与结果契约

```sh
codel backtest --policy ./candidate --baseline ./baseline \
  --dataset ./events.jsonl --mode independent \
  --output ./results/ --progress jsonl
```

所有文件及 JSONL 行携带 `schema_version: 1`。

| 文件 | 内容 |
|---|---|
| `decisions.jsonl` | 全量逐笔双侧决策、路径、命中、证据索引、State 摘要及字段差异 |
| `summary.json` | 总量、可比较量、排除原因、决策变化及兼容性 |
| `transitions.json` | 可比较样本的 outcome 转移矩阵，包含对角线 |
| `coverage.json` | 两侧目标全集、执行次数、命中次数和未覆盖项 |
| `errors.jsonl` | 请求 ID、侧别、阶段、错误码和阻断来源 |
| `manifest.json` | 构建版本、策略 revision、输入摘要、限制、模式及文件校验和 |

从 [tools.rs](../../../packages/codel-cli/src/tools.rs) 抽取覆盖目标枚举和 trace 解析。路径保留顺序与重复访问，Rule 依据 `matched` 判断命中。覆盖率按成功请求去重，跳过的目标不计入执行。

仅双侧成功时比较 `outcome`、`reasons`、`actions` 和 `set`。路径变化单列。异常、缺证据和阻断按此优先级互斥计数，满足 `total = comparable + incomparable`。单策略运行的比较指标为 null。

输入预校验后流式执行，按索引顺序写入临时目录，最后生成 manifest 并原子发布。stderr 输出 JSONL 进度，stdout 返回最终摘要。退出码 `0` 表示完成，`1` 表示任务失败，`2` 表示参数错误，`130` 表示取消。取消不发布半成品。

## 验收与接入

使用[文档入库策略](../../../examples/policies/agent-governance/pipelines/ingest.yaml)，将候选 `record_flag` 的增量从 1 改为 2。连续模式从空 State 开始，同一作者依次提交两份命中文档，模拟扫描和图查询均成功且覆盖完整，扫描直接命中，沿用相同的其他外部观测。

| 请求 | 基线计数与决策 | 候选计数与决策 |
|---|---|---|
| A | 1，REVIEW | 2，REVIEW |
| B | 2，REVIEW | 4，DECLINE |

预期 `comparable=2`、`changed=1`，B 的候选 State 读取指向 A。切换为独立模式，仅提供基线的读取和提交记录，两笔候选均应因提交参数不同而不可比较。

补充回归测试覆盖未来证据、重复 ID、无 trace 记录、提交失败、超过 100 笔变化、取消清理及不同线程数下五份数据文件哈希一致。

Corint Cognition 的 `runtime-tools-modeling/src/evaluate_strategy.rs` 当前只统计 JSON 数组长度并返回固定指标。拟替换为调用上述 CLI，关联 `evaluation_id` 与 manifest，转发进度及取消，验证产物后按 ID 关联标签、计算风险和业务收益。数据准备、候选生成、报告与审批由 Cognition 管理，Corint Decision 继续负责生产部署、在线执行和历史记录导出。
