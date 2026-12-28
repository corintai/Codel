import { api } from "./api"
import { formatJson } from "./request"
import { useEffect, useRef, useState } from "react"
import { DesignButton, DesignDialog } from "./components/design"
import { JsonBlock } from "./components/JsonView"
import { readJob } from "./DockerStatus"
import { pretty, useLabels, type Overrides, type ResponseData, type Selection } from "./model"
import type { Session } from "./session"

type Check = { id: string; passed: boolean | null; detail?: string }

function diagnostic(text: string) {
  try {
    JSON.parse(text)
    return formatJson(text)
  } catch { return text }
}

export default function CaseCheck({ selected, mode, fixtures, session, busy, draft, missing, upgrade }: {
  missing?: string; upgrade: (drivers: string, resume: () => void) => void
  selected: Selection; mode: string; fixtures: Overrides; session: Session; busy: boolean; draft?: Record<string,string>
}) {
  const { t, name } = useLabels()
  const [checks, update] = useState<Check[]>()
  const controller = useRef<AbortController | null>(null)
  useEffect(() => () => controller.current?.abort(), [])
  const { domain, scenario } = selected
  const cases = scenario.examples
  async function verify(replay = false) {
    const docker = !replay && mode === "docker"
    if (controller.current) return
    const job = new AbortController()
    controller.current = job
    const rows: Check[] = []
    update([])
    for (const example of cases) {
      if (job.signal.aborted) break
      try {
        const response = await api("/api/v1/run", {
          method: "POST", signal: job.signal, headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ domain: domain.id, pipeline: scenario.pipeline, case: example.id,
            mode: replay ? "replay" : mode, fixtures: replay ? undefined : fixtures, draft, session: docker ? session.start() : undefined,
            preview: true, verify: true, source: example.source ?? pretty(example.request) }),
        })
        if (!response.ok) throw Error("HTTP " + response.status)
        const data: ResponseData = docker ? await readJob(response, () => {}) : await response.json()
        const passed = data.checks.some(c => c.passed === null) ? null : data.checks.length > 0 && data.checks.every(c => c.passed === true)
        rows.push({ id: example.id, passed, detail: data.error ? diagnostic(data.error) : data.problem ?? (passed ? undefined : pretty({
          expected: example.expected, actual: data.record?.result.Ok, checks: data.checks,
        })) })
      } catch (e) { rows.push({ id: example.id, passed: false, detail: String(e) }) }
      if (!job.signal.aborted) update([...rows])
    }
    if (controller.current === job) controller.current = null
    if (docker && session.reuse) void session.sync()
  }
  return <>
    <DesignButton variant="ghost" disabled={busy} onClick={() => missing ? upgrade(missing, () => void verify()) : void verify()}>{t("Check all", "验证全部")}</DesignButton>
    {mode === "docker" && cases.every(c => c.evidence === "record") && <DesignButton variant="ghost" disabled={busy} onClick={() => void verify(true)}>{t("Replay all", "全部回放")}</DesignButton>}
    {checks && <DesignDialog className="debug-dialog" title={t("Scenario checks", "场景验证")}
      close={() => { controller.current?.abort(); controller.current = null; update(undefined) }}>
      <div className="debug-body">
        <p role="status">{checks.length} / {cases.length} · {checks.filter(c => c.passed).length} {t("passed", "通过")} · {t("No action delivery", "不投递动作")}</p>
        {cases.map((example, i) => <details key={example.id} open={checks[i]?.passed === false}>
          <summary>{name(example)} · {!checks[i] ? "…" : checks[i].passed === null ? t("No expectation", "未设预期") : checks[i].passed
            ? <b className="delivered">{t("Passed", "通过")}</b> : <b className="error">{t("Failed", "失败")}</b>}</summary>
          {checks[i]?.detail && <pre>{checks[i].detail}</pre>}
          <JsonBlock compact label={t("Request", "请求")} source={example.source ?? pretty(example.request)}/>
        </details>)}
      </div>
    </DesignDialog>}
  </>
}
