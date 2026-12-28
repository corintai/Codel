import { api, offline } from "./api"
import { useMenu } from "./navigation"
import { useEffect, useMemo, useRef, useState } from "react"
import { ArrowRight, LoaderCircle } from "lucide-react"
import { DesignInput } from "./components/DesignInput"
import { DesignAlert, DesignBadge, DesignButton, DesignSelect } from "./components/design"
import { JsonValue } from "./components/JsonView"
import { JsonTokens } from "./components/Json"
import { boundaries } from "./boundaries"
import { ConditionChanges } from "./ConditionChanges"
import { useLabels, type Execution, type Run } from "./model"
import { parameters, variant } from "./parameters"
import { readJob } from "./DockerStatus"
import { TestCaseExport, objectDiff } from "./Result"
import type { Session } from "./session"

export function Changes({ before, after }: { before: Execution; after: Execution }) {
  const { t } = useLabels()
  const names: Record<string, string> = {
    set: t("Output fields", "输出字段"), actions: t("Actions", "动作"), reasons: t("Reasons", "决策原因"),
  }
  const decision = objectDiff(JSON.stringify(before.result.Ok), JSON.stringify(after.result.Ok))
  return <>
    <div className="preview-outcome" role="status">
      <span>{t("Baseline", "基准")} <DesignBadge value={before.result.Ok.outcome}/></span>
      <ArrowRight size={18}/>
      <span>{t("Preview", "预览")} <DesignBadge value={after.result.Ok.outcome}/></span>
    </div>
    {decision.filter(d => d.key !== "outcome").map(d => <div className="check-row" key={d.key}>
      <h3>{names[d.key] ?? d.key}</h3>
      <code><JsonValue value={d.before}/> → <JsonValue value={d.after}/></code>
    </div>)}
    <ConditionChanges before={before} after={after}/>
  </>
}

class PreviewError extends Error {}

export default function WhatIf({ run, apply, session, replayOnly }: {
  replayOnly: boolean
  run: Run; apply: (value: string) => void; session: Session
}) {
  const { t, label } = useLabels()
  const fields = useMemo(() => parameters(run.source), [run.source])
  const [fieldId, select] = useMenu("field")
  const field = fields.find(f => String(f.from) === fieldId) ?? fields.find(f => f.type === "number" && !/(?:^|[._])id$/i.test(f.path)) ?? fields[0]
  const key = field?.from
  const [edits, edit] = useState<Record<number, string>>({})
  const [sample, setSample] = useState<{ source: string; record?: Execution; error?: string }>()
  const [running, setRunning] = useState(false)
  const [manual, setManual] = useState<string>()
  const [points, plot] = useState<{ value: string; outcome: string; diagnostic?: string }[]>([])
  const [count, progress] = useState(0)
  const [ranges, range] = useState<Record<number, [string, string]>>({})
  const [scanning, scan] = useState(false)
  const mounted = useRef(true)
  const request = useRef<AbortController | null>(null)
  const source = variant(run.source, fields, edits)
  const [frozen, freeze] = useState(true)
  const docker = !frozen && run.mode === "docker"
  const automatic = !docker || session.reuse
  const current = source === run.source ? { record: run.record, error: undefined } : sample?.source === source ? sample : undefined
  const pending = useRef(false)
  useEffect(() => {
    mounted.current = true
    return () => { mounted.current = false; request.current?.abort() }
  }, [])
  async function evaluate(text: string): Promise<Execution> {
    const controller = new AbortController()
    request.current = controller
    const response = await api("/api/v1/run", {
      signal: controller.signal,
      method: "POST", headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ domain: run.domain.id, pipeline: run.scenario.pipeline, case: run.example.id,
        mode: run.mode, draft: run.draft, runId: frozen ? run.runId : undefined, ignoreRecord: !frozen, session: docker ? session.start() : undefined, fixtures: run.fixtures, source: text, preview: true }),
    })
    if (!response.ok) throw new PreviewError(response.status === 429
      ? t("Playground is busy. Try again.", "Playground 忙，请重试。")
      : t("Preview request failed.", "预览请求失败。") + " HTTP " + response.status)
    const data = docker ? await readJob(response, () => {}) : await response.json()
    if (mounted.current && docker && session.reuse) void session.sync()
    if (!data.record) {
      let diagnostic
      try { diagnostic = JSON.parse(data.error) } catch { /* Plain stderr or a Docker failure. */ }
      if (offline) throw new PreviewError(diagnostic?.message ?? data.error)
      if (diagnostic?.code === "E_INCOMPARABLE")
        throw new PreviewError(replayOnly ? t("This request needs new data. Upgrade to Full from the scenario.", "该请求需要新的数据，请从场景页升级到完整版。") : t("The recording cannot answer this request. Switch to fresh test data.", "原执行记录无法覆盖此次请求，请切换到重新读取测试数据。"))
      if (diagnostic?.code === "E_INPUT_SCHEMA") {
        const field = typeof diagnostic.field === "string" ? " · " + diagnostic.field : ""
        throw new PreviewError(t("Check the value against the input schema.", "请根据输入结构检查字段值。") + field)
      }
      const code = typeof diagnostic?.code === "string" ? " · " + diagnostic.code : ""
      throw new PreviewError(t("Preview failed. Check the input and retry.", "预览失败，请检查输入后重试。") + code)
    }
    return data.record
  }
  // Serialize costly evaluations. Changes while one is running only queue the latest input.
  useEffect(() => {
    if (!source || current || running || scanning || (!automatic && manual !== source)) return
    const timer = window.setTimeout(async () => {
      if (pending.current) return
      pending.current = true
      setRunning(true)
      try {
        const record = await evaluate(source)
        if (mounted.current) setSample({ source, record })
      } catch (e) {
        if (mounted.current) setSample({ source, error: e instanceof PreviewError
          ? e.message : t("Could not read the preview. Check the local server.", "无法读取预览结果，请检查本地服务。") })
      } finally {
        pending.current = false
        if (mounted.current) { setRunning(false); setManual(undefined) }
      }
    }, automatic ? 350 : 0)
    return () => clearTimeout(timer)
  }, [source, manual, running, automatic, scanning, current])
  if (!field) return <p>{t("This request has no editable values.", "请求中没有可调整的值。")}</p>
  const original = field.type === "string" ? JSON.parse(field.raw) : field.raw
  const value = edits[key] ?? original
  const number = Number(field.raw)
  const numeric = field.type === "number"
  const useSlider = numeric && Math.abs(number) < Number.MAX_SAFE_INTEGER / 2
  const date = field.type === "string" && /^\d{4}-\d{2}-\d{2}$/.test(original) && Number.isFinite(Date.parse(original))
  const unit = date ? 86400000 : 1
  const scale = date || Number.isInteger(number) ? 1 : 10 ** Math.min(6, Math.max(2, field.raw.split(".")[1]?.length ?? 2))
  const center = date ? Date.parse(original) / unit : Math.round(number * scale)
  const radius = date ? 365 : Math.abs(center) || 10 * scale
  const display = (tick: number) => date ? new Date(tick * unit).toISOString().slice(0, 10) : String(tick / scale)
  const upper = !date && center > 0 && Number.isSafeInteger(center * 6) ? center * 6 : center + radius
  const [low, high] = ranges[key] ?? (date || useSlider ? [display(center - radius), display(upper)] : ["", ""])
  const parse = (v: string) => date ? Date.parse(v) / unit : v ? Math.round(Number(v) * scale) : NaN
  const min = parse(low), max = parse(high)
  const valid = Number.isSafeInteger(min) && Number.isSafeInteger(max) && min < max && Number.isSafeInteger(max-min)
  function setValue(text: string) { edit({ ...edits, [key]: text }) }
  async function sweep() {
    if (pending.current || !valid) return
    pending.current = true
    plot([])
    progress(0)
    scan(true)
    try {
      const errors = new Map<number, string>()
      const found = await boundaries(min, max, async tick => {
        const text = variant(run.source, fields, { ...edits, [key]: display(tick) })!
        try {
          const record = text === run.source ? run.record! : await evaluate(text)
          return record.result.Ok.outcome
        } catch (e) {
          errors.set(tick, e instanceof PreviewError ? e.message : t("Preview failed", "预览失败"))
          return ""
        }
      }, n => { if (mounted.current) progress(n) }, () => !mounted.current)
      if (mounted.current) plot(found.map(p => ({ value: display(p.n), outcome: p.outcome, diagnostic: errors.get(p.n) })))
    } finally {
      pending.current = false
      if (mounted.current) scan(false)
    }
  }
  return <div className="what-if">
    {replayOnly && <small>{t("Using recorded data. Upgrade to Full from the scenario to try fresh data.", "正在使用记录的数据。请从场景页升级到完整版以使用新数据。")}</small>}
    {!replayOnly && (!offline || run.domain.hasFixture) && <DesignSelect value={frozen ? "frozen" : "fresh"} disabled={running || scanning}
      label={t("Preview data", "预览数据")} onChange={v => { freeze(v === "frozen"); setSample(undefined); plot([]) }}
      options={[["frozen", t("Recorded time and responses", "原执行时间与资源响应")], ["fresh", t("Fresh test data", "重新读取测试数据")]]}/>}
    <small>{t("Previews never deliver actions.", "预览不会投递动作。")}</small>
    <div className="analysis-filter">
      <DesignSelect label={t("Input field", "输入字段")} value={String(key)} disabled={scanning}
        options={fields.map(f => [String(f.from), f.path])} onChange={v => { select(v); plot([]) }}/>
      {field.type === "boolean" ? <DesignSelect label={field.path} disabled={scanning} value={value} onChange={setValue}
        options={[["true", label("true")], ["false", label("false")]]}/> :
        <DesignInput aria-label={field.path} disabled={scanning} type={numeric ? "number" : "text"} value={value} step="any"
          onChange={e => setValue(e.target.value)}/>}
    </div>
    {(useSlider || date) && <div className="analysis-filter">
      {[low, high].map((v, i) => <label key={i}>{i ? t("Upper bound", "上限") : t("Lower bound", "下限")}
        <DesignInput type={date ? "date" : "number"} step="any" disabled={scanning} value={v}
          onChange={e => { range({ ...ranges, [key]: i ? [low,e.target.value] : [e.target.value,high] }); plot([]) }}/>
      </label>)}
    </div>}
    {useSlider && valid && <div className="slider-row">
      <code>{low}</code><DesignInput type="range" disabled={scanning} min={low} max={high} step={1/scale} aria-label={t("Adjust value", "调整数值")}
        value={value || 0} onChange={e => setValue(e.target.value)}/><code>{high}</code>
    </div>}
    <small>{t("Original", "原值")} · <code><JsonTokens source={field.raw}/></code></small>
    {fields.filter(f => Object.hasOwn(edits, f.from) && f.from !== key).map(f =>
      <code key={f.from}>{f.path} → <span className={f.type === "string" ? "json-string" : "json-literal"}>{edits[f.from]}</span></code>)}
    <div className="tools">
      {(!automatic || current?.error) && <DesignButton disabled={running || !source || !!current?.record}
        onClick={() => { setSample(undefined); setManual(source) }}>{t("Preview", "运行预览")}</DesignButton>}
      {(useSlider || date) && automatic && <DesignButton disabled={!valid || running || scanning || !source} onClick={() => void sweep()}>
        {t("Find boundaries", "探测临界值")}
      </DesignButton>}
      <DesignButton variant="ghost" disabled={scanning} onClick={() => { edit({}); plot([]) }}>{t("Reset all", "全部重置")}</DesignButton>
      {current?.record && source && source !== run.source &&
        !offline && <TestCaseExport run={{ ...run, source, record: current.record, recordJson: undefined, replay: undefined, runId: undefined }}/>}
      <DesignButton variant="primary" disabled={running || scanning || !current?.record || source === run.source}
        onClick={() => apply(source!)}>{t("Apply to editor", "应用到编辑器")}</DesignButton>
    </div>
    {(running || scanning) && <p role="status"><LoaderCircle size={14} className="spin"/> {t("Evaluating…", "正在计算…")} {scanning && count}</p>}
    {!!points.length && <small>{t("Observed samples only. Narrow changes between samples may be missed.", "仅展示实际采样结果，采样点之间的短区间可能遗漏。")}</small>}
    {!!points.length && <div className="samples">{points.map(p =>
      <button key={p.value} title={p.diagnostic} disabled={scanning} aria-pressed={value === p.value} onClick={() => setValue(p.value)}>
        <code>{p.value}</code>{p.outcome ? <DesignBadge value={p.outcome}/> : t("Error", "错误")}
      </button>)}</div>}
    {!!points.length && points.every(p => p.diagnostic) && <DesignAlert danger>{points[0].diagnostic}</DesignAlert>}
    {!source && <DesignAlert danger>{t("Enter a valid JSON number.", "请输入有效的 JSON 数字。")}</DesignAlert>}
    {current?.error && <DesignAlert danger>{current.error}</DesignAlert>}
    {current?.record && <Changes before={run.record!} after={current.record}/>}
  </div>
}
