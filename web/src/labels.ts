// Only presentation labels. CLI identifiers and JSON/YAML documents stay intact.
const terms: Record<string, [string, string]> = {
  APPROVE: ["Approved", "通过"], DECLINE: ["Declined", "拒绝"], REVIEW: ["Review", "人工复核"],
  HOLD: ["On hold", "暂缓"], PASS: ["Passed", "放行"],
  PUBLIC: ["Public", "公开"], INTERNAL: ["Internal", "内部"],
  feature: ["Feature", "特征"], lookup: ["Lookup", "查询"], action: ["Action", "动作"],
  model: ["Model", "模型"], list: ["List", "名单"], service: ["Service", "服务"],
  state: ["State", "状态"], commit: ["Commit", "提交"], pipeline: ["Pipeline", "决策流程"],
  route: ["Route", "路由"], conclusion: ["Conclusion", "结论"], decision: ["Decision", "决策"],
  table: ["Table", "决策表"], rule: ["Rule", "规则"], ruleset: ["Ruleset", "规则集"],
  graph: ["Graph", "关系图"], registry: ["Registry", "入口"],
  observe: ["Read", "读取"], reuse: ["Reuse", "复用"], assigned: ["Assignment", "赋值"],
  staged: ["Pending write", "待写入"], edge: ["Next", "下一步"], row: ["Row", "行"],
  parallel_member: ["Parallel step", "并行步骤"], step: ["Step", "步骤"], score: ["Score", "评分"],
  skipped: ["Skipped", "跳过"], veto: ["Veto", "否决"], service_failed: ["Service failed", "服务失败"],
  memory: ["In memory", "内存"], sqlite: ["SQLite", "SQLite"], http: ["HTTP", "HTTP"],
  clickhouse: ["ClickHouse", "ClickHouse"], neo4j: ["Neo4j", "Neo4j"], postgres: ["PostgreSQL", "PostgreSQL"], risingwave: ["RisingWave", "RisingWave"],
  kafka: ["Kafka", "Kafka"], mysql: ["MySQL", "MySQL"], redis: ["Redis", "Redis"],
  true: ["Yes", "是"], false: ["No", "否"],
}
export function term(key: string, language: string) {
  return Object.hasOwn(terms, key) ? terms[key][language === "zh-CN" ? 1 : 0] : key
}

export function outcomeTone(value: string) {
  switch (value) {
    case "APPROVE": case "PASS": return "success"
    case "DECLINE": return "danger"
    case "REVIEW": return "warning"
    case "HOLD": return "info"
    default: return "neutral"
  }
}


export function skippedEvent(event: { condition?: unknown; step?: string; operator?: string; reason?: string },
    t: (en: string, cn: string) => string) {
  const operand = t("Right operand", "右侧操作数")
  const condition = typeof event.condition === "string" ? event.condition :
    event.condition == null ? undefined : JSON.stringify(event.condition)
  const subject = condition ?? event.step ?? (event.operator ? event.operator + " · " + operand : operand)
  const reason = event.reason === "short_circuit"
    ? t("Short circuit · the result was already known.", "短路求值，结果已确定。")
    : event.reason === "guard_false" ? t("Step guard was false.", "步骤前置条件不满足。")
    : event.reason ?? t("Skipped", "已跳过")
  return { subject, reason }
}
