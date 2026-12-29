import { useMenu } from "./navigation"
import { useContext, useRef, useState, type ReactNode } from "react"
import { ChevronRight, ListFilter } from "lucide-react"
import { DesignButton, DesignSelect } from "./components/design"
import { JsonValue } from "./components/JsonView"
import { DesignSearchInput } from "./components/DesignInput"
import { Expression, PolicyContext, Scope, Source, traceTarget } from "./links"
import { outcomeTone, skippedEvent } from "./labels"
import { conditions, operators, useStatus } from "./analysis"
import { useLabels, type Decision, type ResponseData, type Execution, type TraceCondition, type TraceEvent, type TraceNode, type Run } from "./model"

function traceSummary(event: TraceEvent, t: (en: string, cn: string) => string) {
  const { event: kind, data } = event
  if (kind === "skipped" && data == null) return t("Pipeline guard was false.", "流程前置条件不满足。")
  if (kind === "row" && typeof data === "number") return "#" + (data + 1)
  if (kind === "rule" && typeof data === "object" && data && "id" in data) {
    const matched = "matched" in data && data.matched
    return `${String(data.id)} (${matched ? t("matched", "命中") : t("not matched", "未命中")})`
  }
  if (kind === "score" && typeof data === "object" && data && "id" in data && "points" in data && "total" in data) {
    const pts = Number(data.points)
    return `${String(data.id)} (${pts >= 0 ? "+" : ""}${pts} → ${String(data.total)})`
  }
  if (typeof data === "boolean") return data ? t("Yes", "是") : t("No", "否")
  if (typeof data !== "object") return String(data)
}

export function TraceLink({ trace, index, run }: { trace: TraceEvent[]; index: number; run?: Run }) {
  const { t } = useLabels()
  const event = trace[index]
  const to = traceTarget(trace, index)
  const text = traceSummary(event, t)
  if (text !== undefined) return <Source to={to} run={run}>{text}</Source>
  if (event.event === "assigned" && event.data) {
    return <>{Object.entries(event.data).map(([name, value], i) => <span key={name}>
      {i > 0 && ", "}<Source to={to} run={run}>{name}</Source> = <JsonValue value={value}/>
    </span>)}</>
  }
  return <><JsonValue value={event.data}/> <Source to={to} run={run}>{t("View source", "查看源码")}</Source></>
}

function Branch({ title, result, children, open = true }: {
  title: ReactNode; result?: ReactNode; children?: ReactNode; open?: boolean
}) {
  const heading = <><ChevronRight size={14} aria-hidden="true"/><span>{title}</span>{result}</>
  if (!children) return <div className="trace-head leaf">{heading}</div>
  return <details open={open}>
    <summary className="trace-head">{heading}</summary>
    <div className="trace-children">{children}</div>
  </details>
}

function ConditionResult({ value }: { value?: boolean }) {
  const status = useStatus()
  const key = value === undefined ? "error" : value ? "hit" : "miss"
  return <code className="trace-result" data-state={key} title={status(key)}>
    {value === undefined ? status(key) : String(value)}
  </code>
}

// A short circuit may skip a whole nested group. Keep its source structure
// without assigning true/false values to expressions the engine never ran.
function SkippedExpression({ source, pipeline }: { source: unknown; pipeline: string }) {
  if (source && typeof source === "object") {
    const [operator, children] = Object.entries(source)[0] ?? []
    if (Array.isArray(children)) return <span className="trace-omitted-group">
      <code>{operator}</code>
      {children.map((child, i) => <SkippedExpression key={i} source={child} pipeline={pipeline}/>)}
    </span>
  }
  return typeof source === "string" ? <Expression text={source} pipeline={pipeline}/> : <code><JsonValue value={source}/></code>
}

function Comparison({ check, pipeline }: { check: TraceCondition; pipeline: string }) {
  const { expression, operator, left, right, result } = check
  const compared = operator && ("left" in check || "right" in check)
  return <div className="trace-check">
    <Expression text={expression ?? operator ?? ""} pipeline={pipeline}/>
    {compared ? <span className="trace-values">
      <code><JsonValue value={left}/> {operator} <JsonValue value={right}/></code>
      <span> → <ConditionResult value={result}/></span>
    </span> : <ConditionResult value={result}/>}
  </div>
}

function DecisionOutputs({ decision, pipeline, row }: { decision: Decision; pipeline: string; row: number }) {
  const { index } = useContext(PolicyContext)
  const rowKey = "row.pipeline." + pipeline + "." + row
  return <div className="trace-outputs">
    {Object.entries(decision.set ?? {}).map(([key, value]) => {
      const symbol = "set." + pipeline + "." + row + "." + key
      const source = index?.setExpressions.get(symbol)
      return <div key={key}><span>set</span><code>
        <Source to={[symbol, rowKey]}>{key}</Source> = {source && <><Expression text={source} pipeline={pipeline}/> → </>}
        <JsonValue value={value}/>
      </code></div>
    })}
    {decision.reasons?.map(({ code }, i) =>
      <div key={"reason" + i}><span>reason</span><code>{code}</code></div>)}
    {decision.actions?.map(({ action }, i) =>
      <div key={"action" + i}><span>action</span><code>
        <Source to={["emit." + pipeline + "." + row + "." + action, "action." + action, rowKey]}>{action}</Source>
      </code></div>)}
  </div>
}

// Each choice evaluates one top-level guard per attempted row. Older profiles
// only have the selected index, so use order only for a complete first-match prefix.
function attemptedRows(item: TraceNode) {
  const guards = item.conditions ?? []
  const complete = item.row != null && guards.length === item.row + (item.default ? 0 : 1)
  const rows: { row?: number; guard?: TraceCondition }[] = guards.map((guard, i) => ({
    row: guard.row ?? (complete ? i : undefined), guard,
  }))
  if (item.default || (item.row != null && !guards.length)) rows.push({ row: item.row, guard: undefined })
  return rows
}

const singleChildren = ["route", "rule", "ruleset", "table", "pipeline", "conclusion", "decision"] as const
// Keep the original event indices for score and source links. Resource and
// cache diagnostics stay in the raw record, including for older CLI runs.
const decisionEvents = new Set(["step", "skipped", "parallel_member", "row", "score", "rule", "veto", "edge", "assigned"])

export function isDecisionEvent(event: TraceEvent) {
  return decisionEvents.has(event.event) || event.event.endsWith("_failed")
}

export function Trace({ record }: { record: Execution | NonNullable<ResponseData["partial"]> }) {
  const { t, label } = useLabels()
  const status = useStatus()
  const { index } = useContext(PolicyContext)
  const root = useRef<HTMLDivElement>(null)
  const [filterMenu, setFilters] = useMenu("filters")
  const filters = filterMenu === "1"
  const [query, setQuery] = useState("")
  const [scope, setScope] = useMenu("scope")
  const [state, setState] = useMenu("condition")
  const { profile, trace } = record
  const tree = !profile.truncated && profile.pipeline
  const registry = !profile.truncated && profile.registry
  const checks = conditions(record)
  const scopes = [...new Set(checks.map(c => c.path.join("/") || "@"))]
  const search = filters ? query.trim().toLowerCase() : ""
  const filtering = filters && !!(search || state || scope)
  const matches = (text: string) => text.toLowerCase().includes(search)
  const skipped = registry ? [] : profile.events.filter(e => e.kind === "skip").map(e => ({ ...skippedEvent(e, t), condition: e.condition }))
    .filter(e => !filtering || ((state === "skip" || (!state && !scope)) && (matches(e.subject) || matches(e.reason))))
  function toggle(open: boolean) {
    root.current?.querySelectorAll("details").forEach(el => { el.open = open })
  }

  function evidence(items: TraceCondition[], path: string[], pipeline: string, skips: number[] = []): ReactNode {
    if (filtering && scope && (scope === "*" ? !path.length : scope !== (path.join("/") || "@"))) return null
    const rows = items.map((item, i) => {
      const nested = evidence(item.conditions ?? [], path, pipeline, item.skips)
      const key = item.result === undefined ? "error" : item.result ? "hit" : "miss"
      if (!nested && (!matches(item.expression ?? item.operator ?? "") || (filtering && state && key !== state))) return null
      if (nested && !item.expression) return <Branch key={i} title={<code>{item.operator}</code>}
        result={<ConditionResult value={item.result}/>}>{nested}</Branch>
      if (nested) return <div key={i}><Comparison check={item} pipeline={pipeline}/>{nested}</div>
      return <Comparison key={i} check={item} pipeline={pipeline}/>
    }).filter(Boolean)
    const omitted = skips.map(i => {
      const event = profile.events[i]
      if (event?.kind !== "skip" || (filtering && state && state !== "skip")) return null
      const { subject, reason } = skippedEvent(event, t)
      if (!matches(subject) && !matches(reason)) return null
      return <div className="trace-check trace-skip" key={i}>
        <SkippedExpression source={event.condition ?? subject} pipeline={pipeline}/>
        <small title={reason}>{event.reason === "short_circuit" ? t("Skipped · short circuit", "短路跳过") : reason}</small>
      </div>
    }).filter(Boolean)
    return rows.length || omitted.length ? <div className="trace-evidence">{rows}{omitted}</div> : null
  }

  function eventRow(i: number) {
    const e = trace[i]
    return <div className="trace-detail" key={i}>
      <span>{label(e.event)}</span>
      <code><TraceLink trace={trace} index={i}/></code>
    </div>
  }

  function node(kind: string, item: TraceNode, parent: string[], key: string, caller = "", step = ""): ReactNode {
    const { id = "", matched, target, total_score: total, status: runStatus } = item
    const path = ["pipeline", "ruleset", "table"].includes(kind) ? [...parent, id] : parent
    const pipeline = kind === "pipeline" ? id : caller
    const isStep = kind === "step" || kind === "parallel_member"
    const events = item.events ?? []
    const rowTarget = kind === "registry" ? "row.registry"
      : kind === "route" ? "route." + pipeline + "." + step
      : kind === "conclusion" ? "row.ruleset." + parent.at(-1)
      : kind === "table" ? "row.table." + id : "row.pipeline." + pipeline
    const assignments = filtering ? [] : events.filter(i => trace[i]?.event === "assigned")
    const score = trace[events.find(i => trace[i]?.event === "score") ?? -1]?.data
    const result = runStatus === "SKIPPED" || runStatus === "FAILED" ? runStatus
      : matched != null ? (matched ? t("Matched", "命中") : t("Not matched", "未命中"))
      : item.decision?.outcome ?? item.outcome ?? item.conclusion?.signal ?? item.signal ?? item.next ?? runStatus
    const tone = runStatus === "FAILED" ? "danger" : matched ? "success" : outcomeTone(result ?? "")
    const kindName = kind === "parallel_member" ? t("Parallel step", "并行步骤") : kind[0].toUpperCase() + kind.slice(1)
    const hasRows = item.row != null || item.default
    const wrappedRows = kind === "registry" || kind === "table"
    const attempts = hasRows ? attemptedRows(item).map(({ row, guard }, i) => {
      const selected = guard ? guard.result === true : true
      const checks = guard && evidence([guard], path, pipeline)
      if (filtering && !checks) return null
      const decision = selected && kind === "decision" && path.length === 1 && row != null
        ? record.result.Ok : undefined
      const outputs = decision && row != null && (Object.keys(decision.set ?? {}).length ||
        decision.actions?.length || decision.reasons?.length) ?
        <DecisionOutputs decision={decision} pipeline={pipeline} row={row}/> : null
      const title = <>
        <strong title={label(wrappedRows ? "row" : kind)}>{wrappedRows ? "Row" : kindName}</strong>
        {row != null && <> <Source to={rowTarget + "." + row}><code>#{row + 1}</code></Source></>}
        {!guard && item.default && <span className="trace-default">{t("Default", "默认分支")}</span>}
      </>
      return <Branch key={i} title={title}
        result={selected ? <code className="trace-result" data-tone={tone}>{result ?? t("Matched", "命中")}</code>
          : <small className="trace-miss">{t("Not matched", "未命中")}</small>}>
        {checks || outputs ? <>{checks}{outputs}</> : null}
      </Branch>
    }).filter(Boolean) : []
    if (hasRows && !wrappedRows) return attempts.length ? <div key={key}>{attempts}</div> : null
    const checkRows = evidence(hasRows ? [] : item.conditions ?? [], path, pipeline, item.skips)
    const branches = [
      ...attempts,
      ...(item.steps ?? []).map((v, i) => node("step", v, path, "step" + i, pipeline)),
      ...(item.members ?? []).map((v, i) => node("parallel_member", v, path, "member" + i, pipeline)),
      ...(item.rules ?? []).map((v, i) => node("rule", v, path, "rule" + i, pipeline)),
      ...singleChildren.map(k => item[k] && node(k, item[k], path, k, pipeline, id)),
    ].filter(Boolean)
    if (filtering && !checkRows && !branches.length) return null
    const linked = isStep ? "step." + pipeline + "." + id : kind + "." + id
    const call = isStep && !singleChildren.some(k => !!item[k])
      ? index?.stepCalls.get(linked) ?? (item.kind && target ? item.kind + "." + target : undefined) : undefined
    const notes = [item.name, item.mode,
      total != null && t("Total", "总分") + " " + total].filter(Boolean).join(" · ")
    const title = <>
      {kind === "registry" ? <Scope path={[]}/> : <strong title={label(kind)}>{kindName}</strong>}
      {id && <> <Source to={linked} className={isStep ? "trace-step" : "trace-id"}><code>{id}</code></Source></>}
      {score && typeof score === "object" && <small className="trace-score">
        {Number(score.points) >= 0 ? "+" : ""}{String(score.points)} → {String(score.total)}
      </small>}
      {notes && <small>{notes}</small>}
      {call && <small><Source to={[call, call.split(".").slice(0, 2).join(".")]}>{call.replace(".", " · ")}</Source></small>}
      {item.vetoed_by && <small>{label("veto")} <Source to={"rule." + item.vetoed_by}>{item.vetoed_by}</Source></small>}
    </>
    return <Branch key={key} title={title} open={filtering || kind !== "registry" || runStatus === "FAILED"}
      result={result && <code className="trace-result" data-tone={tone}>{result}</code>}>
      {(checkRows || branches.length > 0 || assignments.length > 0) ? <>
        {checkRows}
        {branches}
        {assignments.map(eventRow)}
      </> : null}
    </Branch>
  }

  // Registry checks precede the selected pipeline. Older CLI runs have only
  // scoped profile events, so keep those checks without guessing a parent rule.
  const outside = scopes.map(s => {
    if (s === "@" ? registry : tree) return null
    const scoped = checks.filter(c => (c.path.join("/") || "@") === s)
    const path = scoped[0].path
    const rows = evidence(scoped.map(c => ({
      expression: c.source, result: c.result,
      ...(c.operands && { left: c.operands.left, right: c.operands.right,
        operator: operators[c.operands.operator ?? ""] ?? c.operands.operator }),
    })), path, path[0] ?? "")
    if (!rows) return null
    const route = trace.findIndex(e => !e.path.length && e.event === "row")
    return <Branch key={s} open={filtering || !!path.length} title={<>
      <Scope path={path}/>
      {!path.length && route >= 0 && <> <TraceLink trace={trace} index={route}/></>}
    </>}>{rows}</Branch>
  }).filter(Boolean)
  const entry = registry && node("registry", registry, [], "registry")
  const pipeline = tree && node("pipeline", tree, [], "pipeline")
  const fallback = trace.map((e, i) => {
    if (filtering || !isDecisionEvent(e) || (tree && e.path.length) || registry) return null
    if (e.event === "row" && !e.path.length && scopes.includes("@")) return null
    return eventRow(i)
  })

  return <section className="trace" aria-label={t("Trace", "执行轨迹")}>
    <div className="tools">
      <DesignButton variant="ghost" aria-expanded={filters} onClick={() => setFilters(filters ? "" : "1")}>
        <ListFilter size={14}/>{t("Filter", "筛选")}
      </DesignButton>
      <DesignButton variant="ghost" onClick={() => toggle(true)}>{t("Expand all", "全部展开")}</DesignButton>
      <DesignButton variant="ghost" onClick={() => toggle(false)}>{t("Collapse all", "全部折叠")}</DesignButton>
    </div>
    {filters && <div className="trace-filters">
      <DesignSearchInput placeholder={t("Find expression", "查找表达式")} aria-label={t("Find expression", "查找表达式")}
        value={query} onChange={e => setQuery(e.target.value)}/>
      <DesignSelect label={t("Scope", "范围")} value={scope} onChange={setScope} disabled={!registry && state === "skip"}
        options={[["", t("All scopes", "所有范围")], ["*", t("Policy only", "仅策略")],
          ...scopes.map(s => [s, s === "@" ? label("registry") : s] as [string,string])]}/>
      <DesignSelect label={t("Condition result", "判断结果")} value={state} onChange={setState}
        options={[["", t("All results", "全部结果")], ...["hit", "miss", "error", "skip"]
          .filter(s => s !== "error" || checks.some(c => c.status === s)).map(s => [s, status(s)] as [string,string])]}/>
    </div>}
    <div ref={root} key={JSON.stringify([filtering, scope, state, search])}>
      {!!profile.truncated && <p>{t("Tree limit reached. Showing decision events.", "执行树超出上限，以下显示决策事件。")}</p>}
      {entry}
      {outside}
      {pipeline}
      {fallback}
      {!!skipped.length && <Branch title={<>{t("Skipped checks · All scopes", "跳过的判断 · 全部范围")} · {skipped.length}</>}>
        {skipped.map((e, i) => <div key={i} className="trace-detail">
          <code>{e.condition && typeof e.condition === "object" ? <JsonValue value={e.condition}/> : e.subject}</code><small>{e.reason}</small>
        </div>)}
      </Branch>}
      {filtering && !outside.length && !entry && !pipeline && !skipped.length && <p>{t("No matching conditions.", "没有匹配的条件。")}</p>}
    </div>
  </section>
}
