# 回测策略变更

把信用分门槛从 700 提高到 720，哪些贷款申请会转入人工复核？在仓库根目录，用同一个终端依次运行下面两组命令。每组命令都会执行一次 `codel backtest`。

[示例 CSV 宽表](../../examples/test/risk/underwrite/samples.csv)包含三笔申请。每行都有唯一的 `id`、以 Unix 时间戳（秒）表示的决策时点 `as_of`、请求字段和两项外部资源响应（信用分 `feature.credit_points` 和最长逾期天数 `feature.max_days_late`）。Codel 从本地读取这些数据，回测时不会调用外部服务，这个示例也无需指定 `--resources`。

**第一步，保存基线。** Codel 将原策略、样本和执行结果一起保存在基线目录中。使用真实数据时，请妥善保管该目录。

```sh
work=$(mktemp -d)
codel backtest -p examples/policies/risk \
  --dataset examples/test/risk/underwrite/samples.csv \
  --save-baseline --output "$work/baseline"
```

**第二步，调整门槛并对比结果。** 下面的命令只修改[贷款审批规则](../../examples/policies/risk/pipelines/underwrite.yaml)的临时副本。`--baseline-run` 会复用基线中保存的样本，无需再传 `--dataset`。

```sh
cp -R examples/policies/risk "$work/risk"
sed 's/feature.credit_points < 700/feature.credit_points < 720/' \
  examples/policies/risk/pipelines/underwrite.yaml > "$work/risk/pipelines/underwrite.yaml"
codel backtest -p "$work/risk" \
  --baseline-run "$work/baseline" --output "$work/comparison"
```

终端会显示 **3 笔申请均可比较**。只有信用分为 710 的 `loan-2` 从 `APPROVE`（通过）变为 `REVIEW`（人工复核），通过率从 **66.67% 降至 33.33%**。通过率只统计新旧策略都执行成功的样本。

资源名可以包含点号。例如，`service.risk.records.monthly` 可以表示服务 `risk.records` 的 `monthly` 字段。如果它也能表示服务 `risk` 的嵌套字段 `records.monthly`，请提供能区分两者的 Catalog。仍有歧义时，Codel 会在执行前报 `E_DATASET` 并指出列号。

同一服务新增其他操作，不影响原调用的比较。若操作或两份 Catalog 中的响应契约发生变化，旧响应仍可用于符合要求的一侧。另一侧需要该响应却无法使用时，该条记录标为 `missing`，其余样本继续回测。两侧都不接受的响应会导致样本校验失败。

聚合值写成 `5` 或 `{"aggregate":"MAX","value":5}` 时，Codel 都会按首次使用该响应的调用补齐已知的类型和时间戳信息。如果两次使用的 Catalog 不同，某些数值可能从整数 `5` 变成浮点数 `5.0`。这类差异计入结构变化，摘要会单列仅数值类型发生变化的条数（`numeric_type_only`），其余变化计入 `value_changed`。保存和回放时使用相同的 Catalog 可以保持类型一致。

逐条结果默认保存在 `$work/comparison/results.sqlite`，也可以用 `--output-format jsonl` 输出 JSONL。继续修改策略后，只需重跑第二条 `codel backtest` 命令。可指定新的输出目录，或加上 `--overwrite` 替换上次的对比报告，保留原基线。CSV 列定义、并发执行和报告查询详见[回测指南](backtesting.md)。
