import { RunProgress, SetupInstructions } from "./DockerStatus"
import { offline } from "./api"
import { Downloads, PolicyComparison } from "./Offline"
import { DesignBadge, DesignButton, DesignDialog, DesignIconButton, DesignSelect, DesignTabs } from "./components/design"
import { outcomeTone } from "./labels"
import { useContext, useLayoutEffect, useMemo, useRef, useState } from "react"
import { tabOrder, useMenu, type ResultTab } from "./navigation"
import {
  Activity, ArrowRight, CircleCheck, CirclePause, CircleX, Clock3,
  Download, LoaderCircle, RotateCcw, SearchCheck, SlidersHorizontal,
} from "lucide-react"
import { isEdited, sameValue } from "./request"
import { pretty, useLabels, type DecisionResponse, type Execution, type Progress, type Run } from "./model"
import Actions, { ActionSummary } from "./Actions"
import { ConditionChanges } from "./ConditionChanges"
import { Trace } from "./Trace"
import { downloadRun, fixture, testCaseZip } from "./regression"
import { Binding, PolicyContext, Source } from "./links"
import { JsonBlock, JsonValue } from "./components/JsonView"

function decisionView(run: Run) {
  const record = run.record!
  const response: DecisionResponse | undefined = run.responseJson ? JSON.parse(run.responseJson) : undefined
  const tree = response?.trace.pipeline
  // Previous sessions and truncated trees can still use the final top-level row event.
  const lastRow = tree?.decision?.row ?? record.trace.filter(e => e.event === "row" && e.path.length === 1).at(-1)?.data
  const row = typeof lastRow === "number" ? lastRow : undefined
  const pipeline = tree?.id ?? run.scenario.pipeline
  return { response, decision: response?.decision ?? record.result.Ok, pipeline, row }
}

function Overview({ run, view, openAction }: {
  run: Run; view: ReturnType<typeof decisionView>; openAction: (index: number) => void
}) {
  const { t, name, label } = useLabels()
  const record = run.record!
  const { response, decision, pipeline, row } = view
  const internal = response ? record.result.Ok.reasons?.filter(r => r.visibility !== "PUBLIC") ?? [] : []
  const summary = response?.trace.summary.rules
  const rowKey = `row.pipeline.${pipeline}.${row}`
  const rules = summary ? [] : record.trace.filter(e => e.event === "rule")
  const evaluated = summary?.evaluated ?? rules.length
  const hits = summary?.hits.map(hit => hit.id) ??
    rules.flatMap(e => typeof e.data === "object" && e.data && "matched" in e.data && e.data.matched ? [String(e.data.id)] : [])
  const scores = record.trace.filter(e => e.event === "score" && typeof e.data === "object" && e.data && "total" in e.data)
  const finalScore = scores.at(-1)?.data as { total?: number } | undefined
  const vetoes = record.trace.filter(e => e.event === "veto").map(e => String(e.data))
  return <>
    <h3 className="decision-heading">{t("Decision result", "决策结果")}</h3>
    <dl className="fields">
      <div><dt>{t("Outcome", "决策结论")}</dt>
        <dd><code data-tone={outcomeTone(decision.outcome)}>{decision.outcome}</code></dd></div>
      {Object.entries(decision.set ?? {}).map(([key, value]) =>
        <div key={key}><dt><code>{key}</code></dt><dd><code><JsonValue value={value}/></code></dd></div>)}
    </dl>
    <h3>{t("Actions", "动作")} <small>{decision.actions?.length ?? 0}</small></h3>
    <ActionSummary run={run} actions={decision.actions} open={openAction}/>
    <dl className="decision-meta">
      <div><dt>{t("Pipeline", "决策流程")}</dt><dd><Source to={"pipeline." + pipeline}><code>{pipeline}</code></Source></dd></div>
      <div><dt>{t("Decision row", "命中决策行")}</dt><dd><Source to={rowKey}>{typeof row === "number" ? row + 1 : "—"}</Source></dd></div>
      {!!evaluated && <div>
        <dt>{t("Rules matched", "命中规则")}</dt>
        <dd className="rule-summary">
          <span>{summary?.matched ?? hits.length} / {evaluated}</span>
          {!!hits.length && <span className="rule-tags">{hits.map((id, i) => <Source key={i} to={"rule." + id}><code>{id}</code></Source>)}</span>}
        </dd>
      </div>}
      {finalScore?.total != null && <div><dt>{t("Score total", "累计评分")}</dt><dd><code>{finalScore.total}</code></dd></div>}
      {!!vetoes.length && <div>
        <dt>{t("Veto", "否决规则")}</dt>
        <dd className="rule-tags">{vetoes.map((id, i) => <Source key={i} to={"rule." + id}><code>{id}</code></Source>)}</dd>
      </div>}
      {response?.execution_id && <div><dt>{t("Execution ID", "执行 ID")}</dt><dd><code>{response.execution_id}</code></dd></div>}
      <div><dt>{t("Resource calls", "资源调用")}</dt><dd>{record.observations.length}</dd></div>
    </dl>
    {!!decision.reasons?.length && <>
      <h3>{t("Reasons", "决策原因")}</h3>
      {decision.reasons.map((reason, i) => <p key={i}><code>{reason.code}</code> · {label(reason.visibility)}</p>)}
    </>}
    {!!internal.length && <details>
      <summary>{t("Internal reasons · local only", "内部原因 · 仅本地调试")} · {internal.length}</summary>
      {internal.map((reason, i) => <p key={i}><Source to={rowKey}><code>{reason.code}</code></Source></p>)}
    </details>}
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
        return <div key={c.id}><h4>{name(sample)}</h4><JsonBlock compact label={name(sample)} source={fixtureText(sample)}/></div>
      })}
    </details>}
  </>
}

function fixtureText(sample: Run["example"]) {
  const { request, source, translations, evidence, name_en, id, ...rest } = sample
  return pretty(rest)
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

export function Resources({ record }: { record: Execution }) {
  const { t, label } = useLabels()
  const [kind, setKind] = useMenu("kind")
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
        <dd>{values.has(id) && <code><JsonValue value={values.get(id)}/></code>}</dd>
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
      // Commits group writes across stores. Their outer id and binding
      // are empty, so resolve each state declaration from the write itself.
      const writes = call.kind === "commit" && Array.isArray(call.args) ? call.args.flatMap(write =>
        typeof write?.id === "string" && typeof write?.from === "string"
          ? [{ id: write.id as string, store: write.from as string }] : []) : []
      const feature = call.kind === "lookup" || call.kind === "feature"
      const resource = feature ? "asset" : call.kind === "state" ? "store" : call.kind
      const operation = call.args && typeof call.args === "object" && "operation" in call.args ? call.args.operation : undefined
      const id = (feature ? "feature" : call.kind) + "." + call.id
      return <details key={i} open={i === 0}>
        <summary>{writes.length ? label("commit") : <Source to={[id + "." + operation, id]}>
          <code>{[call.kind, call.id, operation].filter(Boolean).join(".")}</code>
        </Source>}</summary>
        {writes.map((write, n) => <div key={n}>
          <Source to={"state." + write.id}><code>state.{write.id}</code></Source>
          <Binding id={"store." + write.store}/>
        </div>)}
        {call.binding && <Binding id={resource + "." + call.binding}/>}
        <h3>{t("Response", "响应")}</h3>
        <JsonBlock compact source={pretty(response)} label={t("Response", "响应")}/>
        <h3>{t("Call", "调用")}</h3>
        <JsonBlock compact source={pretty(call)} label={t("Call", "调用")}/>
      </details>
    })}
    </DisclosureTools>
    </>}
  </>
}

export function objectDiff(leftSource: string, rightSource: string) {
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

function saveFile(name: string, file: Blob) {
  const link = document.createElement("a")
  link.download = name
  link.href = URL.createObjectURL(file)
  link.click()
  setTimeout(() => URL.revokeObjectURL(link.href), 1000)
}

export function TestCaseExport({ run }: { run: Run }) {
  const { t, name, language } = useLabels()
  const [mode, setMode] = useState<"basic" | "strict" | null>(null)
  const close = () => setMode(null)
  const title = t("Export test case", "导出测试用例")
  const data = useMemo(() => fixture(run.record!), [run.record])
  if (offline || run.replay) return <Downloads run={run}/>
  return <>
    {run.runId && run.draft && <Downloads run={run}/>}
    <DesignButton className="export-case" aria-haspopup="dialog" onClick={() => setMode("basic")}>
      <Download size={14}/>{title}
    </DesignButton>
    {mode && <DesignDialog className="case-dialog" title={title} close={close}>
      <div className="case-options">
        <strong>{name(run.example)}</strong>
        {data ? <>
          <fieldset>
            <legend>{t("Verification", "校验方式")}</legend>
            {(["basic", "strict"] as const).map(value =>
              <label key={value}>
                <input type="radio" name="verification" checked={mode === value} onChange={() => setMode(value)}/>
                <span>{value === "basic" ? t("Basic checks", "基础校验") : t("Strict checks", "严格校验")}
                  <small>{value === "basic"
                    ? t("Check the outcome, output fields and required actions.", "检查决策结果、输出字段和必需的动作。")
                    : t("Match the full decision, action parameters, rule events and resource calls.", "逐项核对完整决策、动作参数、规则事件和资源调用。")}</small>
                </span>
              </label>)}
          </fieldset>
          <p>{t("Includes the request, test assertions, recorded responses and offline instructions.",
            "压缩包包含请求、测试断言、资源响应样本和离线校验说明。")}</p>
        </> : <p>{t("These responses require ordered replay. The ZIP includes the request, call history and replay instructions. Verification is unavailable.",
          "这些响应需要按顺序回放，无法自动校验。压缩包包含请求、调用记录和离线回放说明。")}</p>}
        {run.draft && <p>{t("The temporary policy is not included. Use the same policy when testing offline.",
          "压缩包不含临时策略。离线测试时请使用相同的策略。")}</p>}
        <div className="tools">
          <DesignButton variant="ghost" onClick={close}>{t("Cancel", "取消")}</DesignButton>
          <DesignButton variant="primary" onClick={() => {
            const zip = testCaseZip(run, data, mode === "strict", language)
            saveFile("codel-test-" + run.example.id + ".zip", new Blob([zip], { type: "application/zip" }))
            close()
          }}><Download size={14}/>{t("Download ZIP", "下载 ZIP")}</DesignButton>
        </div>
      </div>
    </DesignDialog>}
  </>
}

function Comparison({ current, runs }: { current: Run; runs: Run[] }) {
  const { name, t, label } = useLabels()
  const policies = useContext(PolicyContext)
  const options = runs.filter(r => r !== current && r.record && r.scenario === current.scenario)
  const [key, setKey] = useMenu("baseline")
  const base = options.find(r => r.id === key) ?? options[0]
  if (!base) return <p>{t("Run another case in this scenario to compare results.", "再运行一次当前场景即可对比结果。")}</p>
  const left = base.record!
  const right = current.record!
  const leftOutcome = left.result.Ok.outcome
  const rightOutcome = right.result.Ok.outcome
  const leftElapsed = left.profile.events.find(e => e.kind === "decision")?.elapsed_us
  const rightElapsed = right.profile.events.find(e => e.kind === "decision")?.elapsed_us
  const fixtureDiffs = objectDiff(pretty(base.fixtures ?? {}), pretty(current.fixtures ?? {}))
  const reqDiffs = objectDiff(base.source, current.source)
  const outDiffs = objectDiff(pretty(left.result.Ok.set ?? {}), pretty(right.result.Ok.set ?? {}))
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
        <dd><code><JsonValue value={before}/></code> → <code><JsonValue value={after}/></code></dd>
      </div>)}</dl>
    </>}
    {!!fixtureDiffs.length && <>
      <h3>{t("Test data changes", "测试数据变化")}</h3>
      {fixtureDiffs.map(({ key, before, after }) => <div key={key}>
        <code>{key}</code> · {before == null ? t("Default", "默认") : <JsonValue value={before}/>} → {after == null ? t("Default", "默认") : <JsonValue value={after}/>}
      </div>)}
    </>}
    <ConditionChanges before={left} after={right}/>
    {!!outDiffs.length && <>
      <h3>{t("Output field changes", "输出字段变化")}</h3>
      <dl className="fields diff-list">{outDiffs.map(({ key: k, before, after }) => <div key={k}>
        <dt><code>{k}</code></dt>
        <dd><code><JsonValue value={before}/></code> → <code><JsonValue value={after}/></code></dd>
      </div>)}</dl>
    </>}
    {[base, current].map((item, i) => <details key={item.id} open={i === 1}>
      <summary>
        {i ? t("Current", "当前") : t("Baseline", "基准")} · {item.time} · {name(item.example)}
        {isEdited(item.source, item.example.request) ? t(" (Edited)", "（已修改）") : ""}
        {" · "}<code title={item.record!.revision}>{item.record!.revision.slice(0, 8)}</code>
      </summary>
      <details><summary>{t("Execution path", "执行路径")}</summary>
        <PolicyContext.Provider value={{ ...policies, open: symbol => policies.open(symbol, item) }}>
          <Trace record={item.record!}/>
        </PolicyContext.Provider>
      </details>
      <h4>{t("Decision", "决策结果")}</h4>
      <JsonBlock compact source={pretty(item.record!.result.Ok)} label={t("Decision", "决策结果")}/>
      <h4>{t("Request", "请求体")}</h4>
      <JsonBlock compact source={item.source} label={t("Request", "请求体")}/>
    </details>)}
  </>
}

function Failure({ run }: { run: Run }) {
  const { t, name } = useLabels()
  const problems = {
    planning: t("Could not prepare action payloads.", "无法生成动作投递参数。"),
    prepare: t("Check that the Docker CLI can reach the local engine.", "请检查 Docker CLI 能否连接到本机引擎。"),
    pull: t("Docker could not download the image. Check your network and access to the image registry, then retry.", "Docker 镜像下载失败。请检查网络和镜像仓库的访问权限后重试。"),
    engine: run.progress?.services.some(s => s.timeline?.some(step => step.state === "colima"))
      ? t("Colima could not start. Run colima start in Terminal to finish setup and see any download errors.", "Colima 启动失败。请在终端运行 colima start 完成初始化，并查看是否有下载错误。")
      : t("Cannot connect to the local Docker engine. Check that it is running or replay the recorded case.", "无法连接本机 Docker 引擎。请检查引擎是否在运行，或回放已录制的用例。"),
    startup: t("Container startup failed. Check Docker or select Replay case to use recorded data.", "容器启动失败。请检查 Docker，或选择“回放用例”使用记录的数据。"),
    evaluating: t("Codel could not evaluate this request.", "Codel 无法执行该请求。"),
    dispatching: t("Could not confirm action delivery.", "无法确认动作投递结果。"),
    verifying: t("Could not verify the message read from Kafka.", "无法验证从 Kafka 回读的消息。"),
    cleanup: t("Cleanup failed. Check the local Docker engine and container ID.", "清理失败，请检查本地 Docker 引擎和容器 ID。"),
  }
  const failed = run.scenario.examples.find(e => e.id === run.failed)
  let parsed: Record<string, unknown> | undefined
  let jsonError = false
  if (run.error) {
    try {
      const value = JSON.parse(run.error)
      jsonError = true
      if (value && typeof value === "object" && !Array.isArray(value)) parsed = value as Record<string, unknown>
    } catch { /* Non-JSON stderr is displayed verbatim. */ }
  }
  const diagnostics = run.error && (jsonError
    ? <JsonBlock compact label={t("Diagnostics", "诊断信息")} source={run.error}/>
    : <pre>{run.error}</pre>)
  return <div role="alert" className="failure">
    <h3>{run.record ? t("Decision preserved", "已保留决策结果") : t("Run failed", "执行失败")} · {name(failed ?? run.example)}</h3>
    {run.replay === "history" && run.status === 409 ? t("This run has expired. Run the case again or replay an exported project.", "该记录已过期。请重新运行用例，或回放之前导出的项目。")
      : run.status === 409 ? t("Project changed. Save drafts before reloading.", "项目已变更，请先保存草稿再刷新。") : run.problem ? <>
      {run.problem === "engine" && run.dockerSetup ? <SetupInstructions issue={run.dockerSetup}/>
        : <p>{problems[run.problem]} {run.status === 504 && t("Timed out.", "操作超时。")}</p>}
      {run.error && <details><summary>{t("Diagnostics", "诊断信息")}</summary>{diagnostics}</details>}
    </> : run.status === 413 ? t("Request exceeds 256 KiB.", "请求超过 256 KiB。")
      : run.status === 429 ? t("Playground busy. Retry shortly or end a Docker session in another tab.", "Playground 忙，请稍后重试或结束其他标签页的 Docker 会话。")
      : run.status === 504 ? t("CLI timed out.", "CLI 执行超时。")
      : parsed ? <>
        <p className="failure-summary">
          {typeof parsed.code === "string" && <code>{parsed.code}</code>}
          {typeof parsed.field === "string" && <span className="failure-field">{t("field", "字段")} <Source to={[parsed.field, "facts." + parsed.field, "file.input-schema.yaml"]}><code>{parsed.field}</code></Source></span>}
          <span>{offline && typeof parsed.message === "string" ? parsed.message : parsed.code === "E_INPUT_SCHEMA" ? t("Check the required fields and their types against the input schema.", "请对照输入结构检查必填字段及其类型。")
            : t("Check the input and policy, then try again.", "请检查输入和策略后重试。")}</span>
        </p>
        <details><summary>{t("CLI diagnostics", "CLI 诊断信息")}</summary>{diagnostics}</details>
      </>
      : run.error ? <details><summary>{t("CLI diagnostics", "CLI 诊断信息")}</summary>{diagnostics}</details> : t("Check the local server and retry.", "请检查本地服务并重试。")}
  </div>
}

function rawResponse(run: Run) {
  if (run.responseJson) return run.responseJson
  // Runs saved before the response contract only have a local record.
  return run.recordJson ?? pretty(run.record)
}


function Details({ run, runs, stale, restore, tab, setTab }: {
  run: Run; runs: Run[]; stale: boolean; restore: () => void
  tab: ResultTab; setTab: (tab: ResultTab) => void
}) {
  const { t, label } = useLabels()
  const record = run.record!
  const response = useMemo(() => rawResponse(run), [run])
  const view = useMemo(() => decisionView(run), [run])
  const pendingAction = useRef<number | null>(null)
  useLayoutEffect(() => {
    if (tab !== "actions" || pendingAction.current == null) return
    const heading = document.getElementById("decision-action-" + pendingAction.current)
    pendingAction.current = null
    heading?.focus({ preventScroll: true })
    // Reveal the action body as well as its heading, especially after a long first action.
    heading?.closest("section")?.scrollIntoView({ block: "nearest" })
  }, [tab])
  const outcome = record.result.Ok.outcome
  const Icon = outcome === "DECLINE" ? CircleX : outcome === "HOLD" ? CirclePause
    : outcome === "REVIEW" ? SearchCheck : CircleCheck
  const elapsed = record.profile.events.find(e => e.kind === "decision")?.elapsed_us
  const failed = run.checks.some(check => check.passed === false)
  const edited = run.checks.at(-1)?.passed === null
  const comparable = runs.filter(r => r !== run && r.record && r.scenario === run.scenario).length
  const tabs: Record<ResultTab, [string, number?]> = {
    overview: [t("Overview", "概览")],
    request: [t("Request", "本次请求")],
    raw: [run.responseJson ? t("Response", "原始响应") : t("Record", "执行记录")],
    trace: [t("Trace", "执行轨迹")],
    resources: [t("Resources", "资源调用"), record.observations.length],
    actions: [t("Actions", "动作"), record.result.Ok.actions?.length],
    compare: [t("Compare", "对比"), comparable || undefined],
  }
  // Each JSON tab keeps its own scroll container and CodeMirror instances for this run.
  function panel(id: ResultTab, content: React.ReactNode) {
    return <div key={id} className="details" role="tabpanel" hidden={id !== tab}
      id={id === tab ? "decision-panel" : undefined} aria-labelledby={`decision-tab-${tabOrder.indexOf(id)}`} tabIndex={0}>
      {content}
    </div>
  }
  return <>
    <div className="verdict" role="status" data-tone={outcomeTone(outcome)}>
      <Icon size={30} />
      <div><strong title={outcome}>{label(outcome)}</strong>
        <span className={failed ? "error" : ""}>{failed ? t("Expectation mismatch", "与预期不符")
          : run.evidence === "history" ? t("Matches the saved decision", "与历史决策一致")
          : run.usedFixtures?.length ? t("Custom data · not checked", "自定义数据，未核对预期")
          : run.ignoreRecord ? t("Unverified · recording skipped", "已跳过记录，未验证")
          : !run.example.expected ? t("No expectation", "未设预期")
          : edited ? t("Edited request · not checked", "已修改请求，未核对预期") : t("Matches expected result", "符合预期")}</span>
      </div>
      {(offline || run.replay) && <small title={String(record.as_of)}>{new Date(record.as_of * 1000).toLocaleString()}</small>}
      {elapsed != null && <span title={t("Engine time", "引擎耗时")}><Clock3 size={14}/>{(elapsed / 1000).toFixed(2)} ms</span>}
    </div>
    {run.problem && <Failure run={run}/>}
    <DesignTabs id="decision" tabs={tabOrder.map(id => tabs[id])} label={t("Decision details", "决策明细")}
      value={tabOrder.indexOf(tab)} change={index => setTab(tabOrder[index])}/>
    {tab === "overview" && panel(tab, <Overview run={run} view={view} openAction={index => {
      pendingAction.current = index
      setTab("actions")
    }}/>)}
    {panel("request", <>
      {stale && <DesignButton className="outline restore-inline" onClick={restore}>
        <RotateCcw size={13}/>{t("Restore to editor", "恢复到编辑区")}
      </DesignButton>}
      <JsonBlock compact source={run.source} label={t("Request JSON", "本次请求 JSON")} copyLabel={t("Copy request", "复制请求")}/>
      {!!Object.keys(run.fixtures ?? {}).length && <>
        <h3>{t("Custom test data", "自定义测试数据")}</h3>
        <JsonBlock compact source={pretty(run.fixtures)} label={t("Custom test data", "自定义测试数据")}
          copyLabel={t("Copy custom test data", "复制自定义测试数据")}/>
      </>}
      <h3>{t("Original case expectations", "原始用例预期")}</h3>
      <JsonBlock compact source={fixtureText(run.example)} label={t("Original case expectations", "原始用例预期")}
        copyLabel={t("Copy original case expectations", "复制原始用例预期")}/>
    </>)}
    {panel("raw", <JsonBlock source={response} label={t("Raw response JSON", "原始响应 JSON")}
      copyLabel={t("Copy response", "复制响应")}/>)}
    {tab === "trace" && panel(tab, <Trace record={record}/>)}
    {tab === "resources" && panel(tab, <Resources record={record}/>)}
    {tab === "actions" && panel(tab, <Actions run={run} pipeline={view.pipeline} row={view.row}/>)}
    {tab === "compare" && panel(tab, <>{run.draft && run.runId && <PolicyComparison key={run.id} run={run}/>}<Comparison current={run} runs={runs}/><TestCaseExport run={run}/></>)}
  </>
}

export default function Result({ tab, setTab, onWhatIf, run, runs, busy, progress, stale, restore }: {
  tab: ResultTab; setTab: (tab: ResultTab) => void; onWhatIf: () => void
  run?: Run; runs: Run[]; busy: boolean; progress?: Progress; stale: boolean; restore: () => void
}) {
  const { t } = useLabels()
  const policies = useContext(PolicyContext)
  function download(item: Run) {
    if ((offline || item.replay) && !confirm(t("This file may contain sensitive data. Continue?", "此文件可能包含敏感数据，确认下载吗？"))) return
    saveFile("codel-" + item.id + ".json", new Blob([downloadRun(item)], { type: "application/json" }))
  }
  return <section className="panel result" aria-busy={busy}>
    <div className="panel-title">
      <h2><Activity size={18}/>{t("Decision", "决策结果")}</h2>
      <div className="tools">
        {run?.record && !busy && <DesignButton variant="ghost" onClick={onWhatIf} aria-haspopup="dialog"
          className="what-if-trigger" aria-label={t("What-if", "假设分析")}>
          <SlidersHorizontal size={14}/><span>{t("What-if", "假设分析")}</span>
        </DesignButton>}
        <DesignIconButton label={t("Download run", "下载记录")}
          onClick={() => download(run!)} disabled={!run || busy}><Download/></DesignIconButton>
      </div>
    </div>
    {busy || !run ? <div className="empty" role="status">
      {busy ? <><LoaderCircle className="spin"/><RunProgress progress={progress}/></>
      : <><Activity/>{t("Run the request to see the decision.", "运行请求后在这里查看决策。")}</>}
    </div> : <>
      {stale && <div className="stale">{t("Showing the previous input.", "正在显示上次请求的结果。")}
        <button onClick={restore}>{t("Restore input", "恢复请求")}</button></div>}
      <PolicyContext.Provider value={{ ...policies, open: (symbol, context) => policies.open(symbol, context ?? run) }}>
      {run.record ? <Details key={run.id} run={run} runs={runs} stale={stale} restore={restore}
        tab={tab} setTab={setTab}/> : <div className="details">
          {run.checks[0]?.passed ? <p>{t("Expected error matched", "错误符合预期")} · {run.checks[0].outcome}</p> : <Failure run={run}/>}
          {run.partial && <>
            <h3>{t("Trace up to failure", "失败前的执行轨迹")}</h3>
            <Trace record={run.partial}/>
            <JsonBlock compact label={t("Resource calls", "资源调用")} source={pretty(run.partial.observations)}/>
          </>}
        </div>}
      </PolicyContext.Provider>
    </>}
  </section>
}
