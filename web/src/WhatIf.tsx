import { useMenu } from "./navigation"
import { useEffect, useMemo, useRef, useState } from "react"
import { ArrowRight, LoaderCircle } from "lucide-react"
import { DesignInput } from "./components/DesignInput"
import { DesignAlert, DesignBadge, DesignButton, DesignSelect } from "./components/design"
import { JsonValue } from "./components/JsonView"
import { JsonTokens } from "./components/Json"
import { Expression, Scope } from "./links"
import { useLabels, type Execution, type Run } from "./model"
import { parameters, variant } from "./parameters"
import { conditionDiff, useStatus } from "./analysis"
import { readJob } from "./DockerStatus"
import { objectDiff } from "./Result"
import type { Session } from "./session"

export function Changes({ before, after }: { before: Execution; after: Execution }) {
  const { t } = useLabels()
  const status = useStatus()
  const names: Record<string, string> = {
    set: t("Output fields", "输出字段"), actions: t("Actions", "动作"), reasons: t("Reasons", "决策原因"),
  }
  const changes = conditionDiff(before, after)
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
    <h3>{t("Changed conditions", "发生变化的条件")} <small>{changes.length}</small></h3>
    {changes.map(({ condition, from, to }) => <div className="check-row" key={condition.key}>
      <div className="check-header"><small><Scope path={condition.path}/></small>
        <span>{status(from)} → <b data-state={to}>{status(to)}</b></span></div>
      <Expression text={condition.source ?? ""} pipeline={condition.path[0] ?? ""}/>
    </div>)}
  </>
}

class PreviewError extends Error {}

export default function WhatIf({ run, apply, session }: {
  run: Run; apply: (value: string) => void; session: Session
}) {
  const { t, label } = useLabels()
  const fields = useMemo(() => parameters(run.source), [run.source])
  const [fieldId, select] = useMenu("field")
  const field = fields.find(f => String(f.from) === fieldId) ?? fields.find(f => f.type === "number") ?? fields[0]
  const key = field?.from
  const [edits, edit] = useState<Record<number, string>>({})
  const [sample, setSample] = useState<{ source: string; record?: Execution; error?: string }>()
  const [running, setRunning] = useState(false)
  const [manual, setManual] = useState<string>()
  const [points, plot] = useState<{ value: string; outcome: string }[]>([])
  const [scanning, scan] = useState(false)
  const mounted = useRef(true)
  const request = useRef<AbortController | null>(null)
  const source = variant(run.source, fields, edits)
  const docker = run.mode === "docker"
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
    const response = await fetch("/api/run", {
      signal: controller.signal,
      method: "POST", headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ domain: run.domain.id, pipeline: run.scenario.pipeline, case: run.example.id,
        mode: run.mode, session: docker ? session.start() : undefined, fixtures: run.fixtures, source: text, preview: true }),
    })
    if (!response.ok) throw new PreviewError(response.status === 429
      ? t("Playground is busy. Try again.", "Playground 忙，请重试。")
      : t("Preview request failed.", "预览请求失败。") + " HTTP " + response.status)
    const data = docker ? await readJob(response, () => {}) : await response.json()
    if (mounted.current && docker && session.reuse) void session.sync()
    if (!data.record) {
      let diagnostic
      try { diagnostic = JSON.parse(data.error) } catch { /* Plain stderr or a Docker failure. */ }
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
  const radius = Math.abs(number) || 10
  const min = number - radius, max = number + radius
  const integer = Number.isInteger(number)
  const step = integer ? 1 : radius / 100
  function setValue(text: string) { edit({ ...edits, [key]: text }) }
  async function sweep() {
    if (pending.current) return
    pending.current = true
    plot([])
    scan(true)
    const values = new Set(Array.from({ length: 7 }, (_, i) => {
      const n = min + (max - min) * i / 6
      return String(integer ? Math.round(n) : Number(n.toPrecision(6)))
    }))
    try {
      for (const point of values) {
        if (!mounted.current) break
        const text = variant(run.source, fields, { ...edits, [key]: point })!
        let outcome = ""
        try {
          const record = text === run.source ? run.record! : await evaluate(text)
          outcome = record.result.Ok.outcome
        } catch { /* A sampled input can be outside the policy's accepted range. */ }
        if (mounted.current) plot(prev => [...prev, { value: point, outcome }])
      }
    } finally {
      pending.current = false
      if (mounted.current) scan(false)
    }
  }
  return <div className="what-if">
    <p>{t("Based on the last run. Previews use fresh state and never deliver actions or enter history.",
      "以上次运行为基准。预览使用独立状态，不投递动作，不写入历史。")}</p>
    <div className="analysis-filter">
      <DesignSelect label={t("Input field", "输入字段")} value={String(key)} disabled={scanning}
        options={fields.map(f => [String(f.from), f.path])} onChange={v => { select(v); plot([]) }}/>
      {field.type === "boolean" ? <DesignSelect label={field.path} disabled={scanning} value={value} onChange={setValue}
        options={[["true", label("true")], ["false", label("false")]]}/> :
        <DesignInput aria-label={field.path} disabled={scanning} type={numeric ? "number" : "text"} value={value} step="any"
          onChange={e => setValue(e.target.value)}/>}
    </div>
    {useSlider && <div className="slider-row">
      <code>{min}</code><DesignInput type="range" disabled={scanning} min={min} max={max} step={step} aria-label={t("Adjust value", "调整数值")}
        value={value || 0} onChange={e => setValue(e.target.value)}/><code>{max}</code>
    </div>}
    <small>{t("Original", "原值")} · <code><JsonTokens source={field.raw}/></code></small>
    {fields.filter(f => Object.hasOwn(edits, f.from) && f.from !== key).map(f =>
      <code key={f.from}>{f.path} → <span className={f.type === "string" ? "json-string" : "json-literal"}>{edits[f.from]}</span></code>)}
    <div className="tools">
      {(!automatic || current?.error) && <DesignButton disabled={running || !source || !!current?.record}
        onClick={() => { setSample(undefined); setManual(source) }}>{t("Preview", "运行预览")}</DesignButton>}
      {useSlider && automatic && <DesignButton disabled={running || scanning || !source} onClick={() => void sweep()}>
        {t("Sample range", "区间采样")}
      </DesignButton>}
      <DesignButton variant="ghost" disabled={scanning} onClick={() => { edit({}); plot([]) }}>{t("Reset all", "全部重置")}</DesignButton>
      <DesignButton variant="primary" disabled={running || scanning || !current?.record || source === run.source}
        onClick={() => apply(source!)}>{t("Apply to editor", "应用到编辑器")}</DesignButton>
    </div>
    {(running || scanning) && <p role="status"><LoaderCircle size={14} className="spin"/> {t("Evaluating…", "正在计算…")}</p>}
    {!!points.length && <div className="samples">{points.map(p =>
      <button key={p.value} disabled={scanning} aria-pressed={value === p.value} onClick={() => setValue(p.value)}>
        <code>{p.value}</code>{p.outcome ? <DesignBadge value={p.outcome}/> : t("Error", "错误")}
      </button>)}</div>}
    {!source && <DesignAlert danger>{t("Enter a valid JSON number.", "请输入有效的 JSON 数字。")}</DesignAlert>}
    {current?.error && <DesignAlert danger>{current.error}</DesignAlert>}
    {current?.record && <Changes before={run.record!} after={current.record}/>}
  </div>
}
