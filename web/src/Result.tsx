import { DesignBadge, DesignButton, DesignIconButton, DesignSelect, DesignTabs } from "./components/design"
import { outcomeTone } from "./labels"
import { lazy, Suspense, useContext, useEffect, useRef, useState } from "react"
import {
  Activity, ArrowRight, Check, CircleCheck, CirclePause, CircleX, Clock3, Copy,
  Download, LoaderCircle, RotateCcw, SearchCheck, Zap,
} from "lucide-react"
import { isEdited, sameValue } from "./request"
import { pretty, useLabels, type Execution, type Run, type TraceEvent } from "./model"
import { fixture, suite } from "./regression"
import { Expression, PolicyContext, Scope, Source, traceTarget } from "./links"

const ResponseViewer = lazy(() => import("./Editor").then(m => ({ default: m.ResponseViewer })))

function Binding({ id }: { id: string }) {
  const { index } = useContext(PolicyContext)
  const { t } = useLabels()
  return <div className="binding-path">
    <Source to={["binding." + id, id]}><code>{id}</code></Source>
    {index?.providers.get(id)?.map(provider =>
      <Source key={provider} to={provider}><code>{provider}</code></Source>)}
    {index?.symbols.has(id) && <Source to={id}>{t("Catalog", "资源目录")}</Source>}
  </div>
}

function traceSummary(event: TraceEvent, t: (en: string, cn: string) => string) {
  const { event: kind, data } = event
  if (kind === "row" && typeof data === "number") return "#" + (data + 1)
  if (kind === "rule" && typeof data === "object" && data && "id" in data) {
    const matched = "matched" in data && data.matched
    return `${String(data.id)} (${matched ? t("matched", "命中") : t("not matched", "未命中")})`
  }
  if (kind === "score" && typeof data === "object" && data && "id" in data && "points" in data && "total" in data) {
    const pts = Number(data.points)
    return `${String(data.id)} (${pts >= 0 ? "+" : ""}${pts} → ${String(data.total)})`
  }
  if (kind === "assigned" && typeof data === "object" && data) {
    return Object.entries(data).map(([k, v]) => `${k} = ${JSON.stringify(v)}`).join(", ")
  }
  if (typeof data === "boolean") return data ? t("Yes", "是") : t("No", "否")
  return typeof data === "object" ? JSON.stringify(data) : String(data)
}

function Overview({ run }: { run: Run }) {
  const { t, name, label } = useLabels()
  const { index } = useContext(PolicyContext)
  const record = run.record!
  const decision = record.result.Ok
  // Use the final top-level row event: earlier row events at path.length === 1 can be step route rows.
  const row = record.trace.filter(event => event.event === "row" && event.path.length === 1).at(-1)
  const pipeline = row?.path[0] ?? run.scenario.pipeline
  const rowKey = `row.pipeline.${pipeline}.${row?.data}`
  const rules = record.trace.filter(e => e.event === "rule")
  const hits = rules.flatMap(e => typeof e.data === "object" && e.data && "matched" in e.data && e.data.matched ? [String(e.data.id)] : [])
  const scores = record.trace.filter(e => e.event === "score" && typeof e.data === "object" && e.data && "total" in e.data)
  const finalScore = scores.at(-1)?.data as { total?: number } | undefined
  const vetoes = record.trace.filter(e => e.event === "veto").map(e => String(e.data))
  const fields = Object.entries(decision.set ?? {})
  return <>
    <dl>
      <div><dt>{t("Pipeline", "决策流程")}</dt><dd><Source to={"pipeline." + pipeline}><code>{pipeline}</code></Source></dd></div>
      <div><dt>{t("Decision row", "命中决策行")}</dt><dd><Source to={rowKey}>{typeof row?.data === "number" ? row.data + 1 : "—"}</Source></dd></div>
      {!!rules.length && <div>
        <dt>{t("Rules matched", "命中规则")}</dt>
        <dd className="rule-summary">
          <span>{hits.length} / {rules.length}</span>
          {!!hits.length && <span className="rule-tags">{hits.map((id, i) => <Source key={i} to={"rule." + id}><code>{id}</code></Source>)}</span>}
        </dd>
      </div>}
      {finalScore?.total != null && <div><dt>{t("Score total", "累计评分")}</dt><dd><code>{finalScore.total}</code></dd></div>}
      {!!vetoes.length && <div>
        <dt>{t("Veto", "否决规则")}</dt>
        <dd className="rule-tags">{vetoes.map((id, i) => <Source key={i} to={"rule." + id}><code>{id}</code></Source>)}</dd>
      </div>}
      <div><dt>{t("Resource calls", "资源调用")}</dt><dd>{record.observations.length}</dd></div>
    </dl>
    {!!decision.reasons?.length && <>
      <h3>{t("Reasons", "决策原因")}</h3>
      {decision.reasons.map((reason, i) => <p key={i}><code>{reason.code}</code> · {label(reason.visibility)}</p>)}
    </>}
    {!!fields.length && <>
      <h3>{t("Output fields", "输出字段")}</h3>
      <dl className="fields">{fields.map(([key, value]) =>
        <div key={key}><dt><code>{key}</code></dt><dd><code>{JSON.stringify(value)}</code></dd></div>)}</dl>
    </>}
    <h3>{t("Actions", "动作")} <small>{decision.actions?.length ?? 0}</small></h3>
    {decision.actions?.length ? decision.actions.map((item, i) => {
      const emit = `emit.${pipeline}.${row?.data}.${item.action}`
      const dest = index?.destinations.get(emit)
      return <div key={i} className="action">
        <span><Zap size={15} /><Source to={[emit, "action." + item.action, rowKey]}><code>{item.action}</code></Source></span>
        {dest && <Binding id={"destination." + dest}/>}
        {item.params && <pre>{pretty(item.params)}</pre>}
      </div>
    }) : <p>{t("No actions requested.", "本次未请求任何动作。")}</p>}
    {run.checks.length > 1 && <>
      <h3>{t("Sequence", "执行顺序")}</h3>
      <dl>{run.checks.map(check => <div key={check.id}>
        <dt>{name(run.scenario.examples.find(e => e.id === check.id)!)}</dt>
        <dd>
          <DesignBadge value={check.outcome}/>
          {check.passed === false && ` ${t("(mismatch)", "（不符）")}`}
        </dd>
      </div>)}</dl>
    </>}
    {run.checks.some(c => c.passed === false) && <details open>
      <summary>{t("Expected results", "预期结果")}</summary>
      {run.checks.filter(c => c.passed === false).map(c => {
        const sample = run.scenario.examples.find(e => e.id === c.id)!
        return <pre key={c.id}>{name(sample)}{fixtureText(sample)}</pre>
      })}
    </details>}
  </>
}

function fixtureText(sample: Run["example"]) {
  const { request, name_en, id, ...rest } = sample
  return "\n" + pretty(rest)
}

function DisclosureTools({ children }: { children: React.ReactNode }) {
  const { t } = useLabels()
  const root = useRef<HTMLDivElement>(null)
  function toggle(open: boolean) {
    root.current?.querySelectorAll("details").forEach(el => { el.open = open })
  }
  return <div ref={root}>
    <div className="tools">
      <DesignButton variant="ghost" onClick={() => toggle(false)}>{t("Collapse all", "全部折叠")}</DesignButton>
      <DesignButton variant="ghost" onClick={() => toggle(true)}>{t("Expand all", "全部展开")}</DesignButton>
    </div>
    {children}
  </div>
}

function ExecutionPath({ record }: { record: Execution }) {
  const { t, label } = useLabels()
  const events = record.trace
  const timings = record.profile.events.filter(e => e.elapsed_us != null && e.id)
  // Group consecutive events by path, preserving event numbers and re-entry order.
  function branch(start: number, end: number, depth: number): React.ReactNode {
    const children = []
    for (let i = start; i < end;) {
      const event = events[i]
      if (event.path.length > depth) {
        const id = event.path[depth]
        let next = i + 1
        while (next < end && events[next].path[depth] === id) next++
        children.push(<details className="trace-branch" key={i} open>
          <summary><Scope path={[id]}/> <small>{next - i}</small></summary>
          {branch(i, next, depth + 1)}
        </details>)
        i = next
        continue
      }
      const id = typeof event.data === "object" ? event.data.id : event.data
      const time = timings.findIndex(e => e.kind === event.event && e.id === id && sameValue(e.scope, event.path))
      const elapsed = time === -1 ? undefined : timings.splice(time, 1)[0].elapsed_us
      children.push(<div className="trace-event" key={i}>
        <small>{i + 1}</small>
        <code><b>{label(event.event)}</b> <Source to={traceTarget(events, i)}>{traceSummary(event, t)}</Source></code>
        {elapsed != null && <small>{elapsed} µs</small>}
      </div>)
      i++
    }
    return children
  }
  return <div className="trace">{branch(0, events.length, 0)}</div>
}

const operators: Record<string, string> = { Ge: "≥", Gt: ">", Le: "≤", Lt: "<", Ne: "≠", Eq: "=", In: "in", NotIn: "not in" }

function Trace({ record }: { record: Execution }) {
  const { t, label } = useLabels()
  const [filter, setFilter] = useState<"all" | "true" | "false" | "err">("all")
  const skipped = record.profile.events.filter(e => e.kind === "skip")
  const conditions = record.profile.events.flatMap((e, i, events) => {
    if (e.kind !== "condition") return []
    const previous = events[i - 1]
    return [{ ...e, operands: previous?.kind === "comparison" ? previous : undefined }]
  })
  const counts = {
    all: conditions.length,
    true: conditions.filter(e => e.result?.Ok === true).length,
    false: conditions.filter(e => e.result?.Ok === false).length,
    err: conditions.filter(e => e.result && "Err" in e.result).length,
  }
  const visible = conditions.filter(e => {
    if (filter === "true") return e.result?.Ok === true
    if (filter === "false") return e.result?.Ok === false
    if (filter === "err") return !!(e.result && "Err" in e.result)
    return true
  })
  return <DisclosureTools>
    <details open><summary>{t("Execution path", "执行路径")} · {record.trace.length}</summary>
      <ExecutionPath record={record}/>
    </details>
    <details open><summary>{t("Conditions", "条件判断")} · {conditions.length}</summary>
      {conditions.length > 0 && <div className="chips">
        <button aria-pressed={filter === "all"} onClick={() => setFilter("all")}>
          {t("All", "全部")} <small>{counts.all}</small>
        </button>
        <button aria-pressed={filter === "true"} onClick={() => setFilter("true")}>
          {label("true")} <small>{counts.true}</small>
        </button>
        <button aria-pressed={filter === "false"} onClick={() => setFilter("false")}>
          {label("false")} <small>{counts.false}</small>
        </button>
        {counts.err > 0 && <button aria-pressed={filter === "err"} onClick={() => setFilter("err")}>
          {t("Error", "错误")} <small>{counts.err}</small>
        </button>}
      </div>}
      {visible.map((event, i) => {
        const isErr = !!(event.result && "Err" in event.result)
        const value = String(event.result?.Ok ?? "—")
        const tone = isErr ? "danger" : event.result?.Ok ? "success" : "neutral"
        return <div className="condition" key={i}>
          <span><small><Scope path={event.scope ?? []}/></small>
            <Expression text={event.source ?? ""} pipeline={event.scope?.[0] ?? ""}/>
            {event.operands && <code className="operands">
              {JSON.stringify(event.operands.left)} {operators[event.operands.operator ?? ""] ?? event.operands.operator} {JSON.stringify(event.operands.right)}
            </code>}
            {isErr && <code>{JSON.stringify(event.result?.Err)}</code>}
          </span>
          <code data-tone={tone}>{isErr ? t("Error", "错误") : label(value)}</code>
        </div>
      })}
    </details>
    {!!skipped.length && <details>
      <summary>{t("Skipped conditions", "跳过的条件")} · {skipped.length}</summary>
      {skipped.map((e, i) => <div key={i} className="condition">
        <code>{e.condition}</code>
        <small>{e.reason === "short_circuit" ? t("Short circuit", "短路求值") : e.reason}</small>
      </div>)}
    </details>}
  </DisclosureTools>
}

function Resources({ record }: { record: Execution }) {
  const { t, label } = useLabels()
  const [kind, setKind] = useState("")
  const calls = record.observations
  const kinds = [...new Set(calls.map(o => o.call.kind))]
  const activeKind = kinds.includes(kind) ? kind : ""
  const values = new Map<string, unknown>()
  for (const { call, response } of calls) {
    if (!["lookup", "feature"].includes(call.kind) || !("Ok" in response)) continue
    const result = response.Ok
    if (result && typeof result === "object" && "value" in result) values.set("feature." + call.id, result.value)
  }
  const features = [...new Set(record.trace.filter(e => e.event === "observe" && String(e.data).startsWith("feature.")).map(e => String(e.data)))]
  return <>
    {!!features.length && <>
      <h3>{t("Evaluated features", "已计算特征")}</h3>
      <dl className="fields">{features.map(id => <div key={id}>
        <dt><Source to={id}><code>{id}</code></Source></dt>
        <dd>{values.has(id) && <code>{JSON.stringify(values.get(id))}</code>}</dd>
      </div>)}</dl>
    </>}
    {!calls.length ? <p>{t("No external calls in this run.", "本次执行没有外部调用。")}</p> : <>
    <div className="chips">
      <button aria-pressed={activeKind === ""} onClick={() => setKind("")}>
        {t("All", "全部")} <small>{calls.length}</small>
      </button>
      {kinds.map(key => {
        const count = calls.filter(o => o.call.kind === key).length
        return <button key={key} aria-pressed={activeKind === key} onClick={() => setKind(key)}>
          {label(key)} <small>{count}</small>
        </button>
      })}
    </div>
    <DisclosureTools key={activeKind}>
    {calls.filter(o => !activeKind || o.call.kind === activeKind).map(({ call, response }, i) => {
      const feature = call.kind === "lookup" || call.kind === "feature"
      const resource = feature ? "asset" : call.kind === "state" ? "store" : call.kind
      const operation = call.args && typeof call.args === "object" && "operation" in call.args ? call.args.operation : undefined
      const id = (feature ? "feature" : call.kind) + "." + call.id
      return <details key={i} open={i === 0}>
        <summary><Source to={[id + "." + operation, id]}>
          <code>{[call.kind, call.id, operation].filter(Boolean).join(".")}</code>
        </Source></summary>
        {call.binding && <Binding id={resource + "." + call.binding}/>}
        <h3>{t("Response", "响应")}</h3><pre>{pretty(response)}</pre>
        <h3>{t("Call", "调用")}</h3><pre>{pretty(call)}</pre>
      </details>
    })}
    </DisclosureTools>
    </>}
  </>
}

function objectDiff(leftSource: string, rightSource: string) {
  try {
    const a = JSON.parse(leftSource) as Record<string, unknown>
    const b = JSON.parse(rightSource) as Record<string, unknown>
    if (!a || !b || typeof a !== "object" || typeof b !== "object") return []
    const keys = [...new Set([...Object.keys(a), ...Object.keys(b)])]
    return keys.filter(k => !sameValue(a[k], b[k])).map(k => ({ key: k, before: a[k], after: b[k] }))
  } catch {
    return []
  }
}

function downloadJson(name: string, json: string) {
  const link = document.createElement("a")
  link.download = name
  link.href = URL.createObjectURL(new Blob([json], { type: "application/json" }))
  link.click()
  setTimeout(() => URL.revokeObjectURL(link.href), 1000)
}

function Regression({ run }: { run: Run }) {
  const { t } = useLabels()
  const record = run.record!
  const data = fixture(record)
  const filename = run.example.id
  const mode = data ? "verify" : "explain"
  const args = data
    ? `--suite ${filename}.suite.json --fixture ${filename}.fixture.json`
    : `--as-of ${record.as_of} --facts ${filename}.facts.json --fixture ${filename}.observations.json`
  return <div className="export">
    <DesignButton className="outline" onClick={() => downloadJson(filename + ".suite.json", suite(record, run.source))}>
      <Download size={14}/>{t("Export regression case", "导出回归用例")}
    </DesignButton>
    {data ? <DesignButton className="outline" onClick={() => downloadJson(filename + ".fixture.json", pretty(data))}>
      <Download size={14}/>{t("Export fixture", "导出响应样本")}
    </DesignButton> : <>
      <span>{t("These replies cannot share one fixture. Export the request and observations to replay them in order.", "响应无法合并成单个样本。请导出请求和调用记录，按原顺序回放。")}</span>
      <DesignButton className="outline" onClick={() => downloadJson(filename + ".facts.json", run.source)}>
        <Download size={14}/>{t("Export request", "导出请求")}
      </DesignButton>
      <DesignButton className="outline" onClick={() => downloadJson(filename + ".observations.json", pretty(record.observations))}>
        <Download size={14}/>{t("Export observations", "导出调用记录")}
      </DesignButton>
    </>}
    <details><summary>{data ? t("Verify offline", "离线验证") : t("Replay offline", "离线回放")}</summary>
      <p>{t("Save both files to the project root, then run", "将这两个文件保存到项目根目录后运行")}</p>
      <pre>{`target/debug/codel catalog project --offline < examples/config/${run.domain.id}/bindings.yaml > ${filename}.catalog.json
target/debug/codel ${mode} --offline --policy examples/policies/${run.domain.id} --catalog ${filename}.catalog.json ${args}`}</pre>
    </details>
  </div>
}

function Comparison({ current, runs }: { current: Run; runs: Run[] }) {
  const { name, t, label } = useLabels()
  const policies = useContext(PolicyContext)
  const options = runs.filter(r => r !== current && r.record && r.scenario === current.scenario)
  const [key, setKey] = useState("")
  const base = options.find(r => r.id === key) ?? options[0]
  if (!base) return <p>{t("Run another case in this scenario to compare results.", "再运行一次当前场景即可对比结果。")}</p>
  const left = base.record!
  const right = current.record!
  const leftOutcome = left.result.Ok.outcome
  const rightOutcome = right.result.Ok.outcome
  const leftElapsed = left.profile.events.find(e => e.kind === "decision")?.elapsed_us
  const rightElapsed = right.profile.events.find(e => e.kind === "decision")?.elapsed_us
  const diff = right.trace.findIndex((event, i) => !sameValue(event, left.trace[i]))
  const first = diff < 0 && left.trace.length > right.trace.length ? right.trace.length : diff
  const reqDiffs = objectDiff(base.source, current.source)
  const outDiffs = objectDiff(pretty(left.result.Ok.set ?? {}), pretty(right.result.Ok.set ?? {}))
  const leftEvent = first !== -1 ? left.trace[first] : undefined
  const rightEvent = first !== -1 ? right.trace[first] : undefined
  return <>
    <span>{t("Compare with", "对比基准")}</span>
    <DesignSelect value={base.id} label={t("Compare with", "对比基准")} onChange={setKey}
      options={options.map(o => [o.id, [
        o.time, name(o.example) + (isEdited(o.source, o.example.request) ? t(" (Edited)", "（已修改）") : ""),
        label(o.record!.result.Ok.outcome), o.record!.revision.slice(0, 8),
      ].join(" · ")])}/>
    <div className="compare">
      <DesignBadge value={leftOutcome}/>
      <ArrowRight size={16}/>
      <DesignBadge value={rightOutcome}/>
      {leftElapsed != null && rightElapsed != null && <small className="compare-time">
        {(leftElapsed / 1000).toFixed(2)} ms → {(rightElapsed / 1000).toFixed(2)} ms
      </small>}
    </div>
    {!!reqDiffs.length && <>
      <h3>{t("Request changes", "请求变化")}</h3>
      <dl className="fields diff-list">{reqDiffs.map(({ key: k, before, after }) => <div key={k}>
        <dt><Source to={"facts." + k}><code>{k}</code></Source></dt>
        <dd><code>{before === undefined ? "—" : JSON.stringify(before)}</code> → <code>{after === undefined ? "—" : JSON.stringify(after)}</code></dd>
      </div>)}</dl>
    </>}
    {!!outDiffs.length && <>
      <h3>{t("Output field changes", "输出字段变化")}</h3>
      <dl className="fields diff-list">{outDiffs.map(({ key: k, before, after }) => <div key={k}>
        <dt><code>{k}</code></dt>
        <dd><code>{before === undefined ? "—" : JSON.stringify(before)}</code> → <code>{after === undefined ? "—" : JSON.stringify(after)}</code></dd>
      </div>)}</dl>
    </>}
    <h3>{first === -1 ? t("Identical trace events", "执行事件一致") : t("First different event", "首个不同事件") + " #" + (first + 1)}</h3>
    {first !== -1 && <div className="trace-diff">
      <div>
        <small>{t("Baseline", "基准")}{leftEvent ? ` · ${leftEvent.path.join(" / ") || "registry"}` : ""}</small>
        <code>{leftEvent ? <><b>{label(leftEvent.event)}</b> <Source run={base} to={traceTarget(left.trace, first)}>{traceSummary(leftEvent, t)}</Source></> : "—"}</code>
      </div>
      <div>
        <small>{t("Current", "当前")}{rightEvent ? ` · ${rightEvent.path.join(" / ") || "registry"}` : ""}</small>
        <code>{rightEvent ? <><b>{label(rightEvent.event)}</b> <Source to={traceTarget(right.trace, first)}>{traceSummary(rightEvent, t)}</Source></> : "—"}</code>
      </div>
    </div>}
    {[base, current].map((item, i) => <details key={item.id} open={i === 1}>
      <summary>
        {i ? t("Current", "当前") : t("Baseline", "基准")} · {item.time} · {name(item.example)}
        {isEdited(item.source, item.example.request) ? t(" (Edited)", "（已修改）") : ""}
        {" · "}<code title={item.record!.revision}>{item.record!.revision.slice(0, 8)}</code>
      </summary>
      <details><summary>{t("Execution path", "执行路径")}</summary>
        <PolicyContext.Provider value={{ ...policies, open: symbol => policies.open(symbol, item) }}>
          <ExecutionPath record={item.record!}/>
        </PolicyContext.Provider>
      </details>
      <h4>{t("Decision", "决策结果")}</h4>
      <pre>{pretty(item.record!.result.Ok)}</pre>
      <h4>{t("Request", "请求体")}</h4>
      <pre>{item.source}</pre>
    </details>)}
  </>
}

function Failure({ run }: { run: Run }) {
  const { t, name } = useLabels()
  const problems = {
    prepare: t("Check the Docker CLI and database tools. PostgreSQL and RisingWave require psql.", "请检查 Docker CLI 和数据库工具。PostgreSQL 和 RisingWave 需要 psql。"),
    startup: t("Container startup failed. Check the local Docker engine, image downloads and Colima on macOS.", "容器启动失败。请检查本地 Docker 引擎、镜像下载以及 macOS 上的 Colima。"),
    evaluating: t("Codel could not evaluate this request.", "Codel 无法执行该请求。"),
    dispatching: t("Codel could not confirm delivery to the local broker.", "Codel 未能确认本地 Kafka 投递结果。"),
    verifying: t("Could not verify the message read from Kafka.", "无法验证从 Kafka 回读的消息。"),
    cleanup: t("Cleanup failed. Check the local Docker engine and container ID.", "清理失败，请检查本地 Docker 引擎和容器 ID。"),
  }
  const failed = run.scenario.examples.find(e => e.id === run.failed)
  let parsed: Record<string, unknown> | undefined
  if (run.error) {
    try {
      const value = JSON.parse(run.error)
      if (value && typeof value === "object" && !Array.isArray(value)) parsed = value as Record<string, unknown>
    } catch { /* Non-JSON stderr is displayed verbatim. */ }
  }
  return <div role="alert" className="failure">
    <h3>{t("Run failed", "执行失败")} · {name(failed ?? run.example)}</h3>
    {run.problem ? <>
      <p>{problems[run.problem]} {run.status === 504 && t("Timed out.", "操作超时。")}</p>
      {run.error && <details><summary>{t("Diagnostics", "诊断信息")}</summary><pre>{run.error}</pre></details>}
    </> : run.status === 413 ? t("Request exceeds 256 KiB.", "请求超过 256 KiB。")
      : run.status === 429 ? t("Too many concurrent simulations. Retry in a moment.", "并发模拟请求过多，请稍后重试。")
      : run.status === 504 ? t("CLI timed out.", "CLI 执行超时。")
      : parsed ? <>
        <p className="failure-summary">
          {typeof parsed.code === "string" && <code>{parsed.code}</code>}
          {typeof parsed.field === "string" && <span className="failure-field">{t("field", "字段")} <Source to={[parsed.field, "facts." + parsed.field, "file.input-schema.yaml"]}><code>{parsed.field}</code></Source></span>}
          <span>{parsed.code === "E_INPUT_SCHEMA" ? t("Check the required fields and their types against the input schema.", "请对照输入结构检查必填字段及其类型。")
            : t("Check the input and policy, then try again.", "请检查输入和策略后重试。")}</span>
        </p>
        <details><summary>{t("CLI diagnostics", "CLI 诊断信息")}</summary><pre>{pretty(parsed)}</pre></details>
      </>
      : run.error ? <details><summary>{t("CLI diagnostics", "CLI 诊断信息")}</summary><pre>{run.error}</pre></details> : t("Check the local server and retry.", "请检查本地服务并重试。")}
  </div>
}

function Details({ run, runs, stale, restore, tab, setTab }: {
  run: Run; runs: Run[]; stale: boolean; restore: () => void
  tab: number; setTab: (index: number) => void
}) {
  const { t, label } = useLabels()
  const record = run.record!
  const outcome = record.result.Ok.outcome
  const Icon = outcome === "DECLINE" ? CircleX : outcome === "HOLD" ? CirclePause
    : outcome === "REVIEW" ? SearchCheck : CircleCheck
  const elapsed = record.profile.events.find(e => e.kind === "decision")?.elapsed_us
  const failed = run.checks.some(check => check.passed === false)
  const edited = run.checks.at(-1)?.passed === null
  const comparable = runs.filter(r => r !== run && r.record && r.scenario === run.scenario).length
  const tabs: [string, number?][] = [
    [t("Overview", "概览")],
    [t("Trace", "执行轨迹"), record.trace.length],
    [t("Resources", "资源调用"), record.observations.length],
    [t("Compare", "对比"), comparable || undefined],
    [t("Raw", "原始响应")],
    [t("Request", "本次请求")],
  ]
  return <>
    <div className="verdict" role="status" data-tone={outcomeTone(outcome)}>
      <Icon size={30} />
      <div><strong title={outcome}>{label(outcome)}</strong>
        <span className={failed ? "error" : ""}>{failed ? t("Expectation mismatch", "与预期不符")
          : edited ? t("Edited request · not checked", "已修改请求，未核对预期") : t("Matches expected result", "符合预期")}</span>
      </div>
      {elapsed != null && <span title={t("Engine time", "引擎耗时")}><Clock3 size={14}/>{(elapsed / 1000).toFixed(2)} ms</span>}
    </div>
    <DesignTabs id="decision" tabs={tabs} label={t("Decision details", "决策明细")} value={tab} change={setTab}/>
    <div className="details" role="tabpanel" id="decision-panel" aria-labelledby={`decision-tab-${tab}`}
      tabIndex={0} key={`${run.id}:${tab}`}>
      {tab === 0 && <Overview run={run}/>}
      {tab === 1 && <Trace record={record}/>}
      {tab === 2 && <Resources record={record}/>}
      {tab === 3 && <><Comparison current={run} runs={runs}/><Regression run={run}/></>}
      {tab === 4 && <Suspense fallback={<pre>{pretty(record)}</pre>}>
        <ResponseViewer source={pretty(record)} fold={t("Collapse all", "全部折叠")} expand={t("Expand all", "全部展开")}/>
      </Suspense>}
      {tab === 5 && <>
        {stale && <DesignButton className="outline restore-inline" onClick={restore}>
          <RotateCcw size={13}/>{t("Restore to editor", "恢复到编辑区")}
        </DesignButton>}
        <pre>{run.source}</pre>
        <h3>{t("Original case expectations", "原始用例预期")}</h3>
        <pre>{fixtureText(run.example).trim()}</pre>
      </>}
    </div>
  </>
}

export default function Result({ run, runs, busy, stale, restore }: {
  run?: Run; runs: Run[]; busy: boolean; stale: boolean; restore: () => void
}) {
  const { t } = useLabels()
  // Details unmounts while a simulation runs. Keep the tab for this scenario.
  const policies = useContext(PolicyContext)
  const [tab, setTab] = useState(0)
  const [copied, setCopied] = useState<boolean>()
  useEffect(() => { setCopied(undefined) }, [run?.id])
  const raw = run?.record ? pretty(run.record) : run?.error
  async function copy() {
    try {
      await navigator.clipboard.writeText(raw!)
      setCopied(true)
    } catch { setCopied(false) }
    setTimeout(() => setCopied(undefined), 1800)
  }
  function download(item: Run) {
    const { domain, scenario, example, ...rest } = item
    const file = { domain: domain.id, pipeline: scenario.pipeline, case: example.id, ...rest }
    downloadJson("codel-" + item.id + ".json", pretty(file))
  }
  return <section className="panel result" aria-busy={busy}>
    <div className="panel-title">
      <h2><Activity size={18}/>{t("Decision", "决策结果")}</h2>
      <div className="tools">
        {copied === true && <small role="status">{t("Copied", "已复制")}</small>}
        {copied === false && <small role="alert">{t("Copy failed", "复制失败")}</small>}
        <DesignIconButton label={t("Copy response", "复制响应")}
          onClick={copy} disabled={!raw || busy}>
          {copied ? <Check/> : <Copy/>}</DesignIconButton>
        <DesignIconButton label={t("Download run", "下载记录")}
          onClick={() => download(run!)} disabled={!run || busy}><Download/></DesignIconButton>
      </div>
    </div>
    {busy || !run ? <div className="empty" role="status">
      {busy ? <><LoaderCircle className="spin"/>{t("Running Codel…", "正在运行 Codel…")}</>
      : <><Activity/>{t("Run the request to see the decision.", "运行请求后在这里查看决策。")}</>}
    </div> : <>
      {stale && <div className="stale">{t("Showing the previous input.", "正在显示上次请求的结果。")}
        <button onClick={restore}>{t("Restore input", "恢复请求")}</button></div>}
      <PolicyContext.Provider value={{ ...policies, open: (symbol, context) => policies.open(symbol, context ?? run) }}>
      {run.record ? <Details run={run} runs={runs} stale={stale} restore={restore}
        tab={tab} setTab={setTab}/> : <Failure run={run}/>}
      </PolicyContext.Provider>
    </>}
  </section>
}
