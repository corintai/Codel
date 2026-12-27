import { useState } from "react"
import { Download, RefreshCw } from "lucide-react"
import { DesignButton, DesignIconButton } from "./components/design"
import { downloadOffline, post } from "./api"
import { useLabels, type Catalog, type Run, type Selection } from "./model"

export function ProjectInfo({ catalog, selected, busy, dirty, run }: {
  catalog: Catalog; selected: Selection; busy: boolean; dirty: boolean; run?: Run
}) {
  const { t } = useLabels()
  const [loading, setLoading] = useState(false)
  const source = catalog.origin === "examples" ? t("Built-in examples", "内置示例")
    : catalog.origin === "policy" ? t("Local policy", "本地策略") : t("Local repository", "本地仓库")
  const mode = run?.evidence ?? selected.example.evidence
  const data = mode === "frozen" ? t("Frozen", "冻结试算")
    : run?.replay || mode === "history" || mode === "replay" ? t("Replay", "回放")
    : run?.deliveryTest ? t("Test delivery", "测试投递")
    : catalog.capabilities?.simulator ? (selected.scenario.containers.length ? "Docker" : t("Local simulation", "本地模拟"))
    : catalog.capabilities?.live ? t("Live", "实时")
    : mode === "record" ? t("Replay", "记录回放")
    : mode === "fixture" ? t("Fixture", "模拟数据") : t("Offline", "离线")
  async function reload() {
    if (dirty && !confirm(t("Reload discards your request and policy drafts. Download changes first. Continue?",
      "刷新会丢弃请求和策略草稿，请先下载需要保留的修改。继续刷新吗？"))) return
    setLoading(true)
    try {
      const response = await post("reload", {})
      if (response.status === 409) location.reload()
      else if (!response.ok) throw Error((await response.json()).error)
      else location.reload()
    } catch (e) { alert(String(e)) }
    finally { setLoading(false) }
  }
  return <div className="run-mode offline-mode" title={[selected.domain.id, selected.domain.revision, selected.domain.catalogRevision, catalog.snapshot].filter(Boolean).join("\n")}>
    <small>{source} · {data} <code>{selected.domain.revision?.slice(0, 7)}</code></small>
    <DesignIconButton disabled={busy || loading} label={t("Reload project", "刷新项目")} onClick={() => void reload()}><RefreshCw size={15}/></DesignIconButton>
  </div>
}

export function Downloads({ run }: { run: Run }) {
  const { t } = useLabels()
  const [error, setError] = useState("")
  async function save(kind: string) {
    setError("")
    if (!confirm(t("This download can include sensitive policy and decision data. Continue?", "下载内容可能包含敏感策略和决策数据，确认下载吗？"))) return
    try {
      if (await downloadOffline(run.runId!, kind)) {
        setError(t("These responses require ordered replay. The download contains a replay project.",
          "这些响应需要按顺序回放，已下载回放项目。"))
      }
    } catch (e) { setError(String(e)) }
  }
  return <>
    <div className="chips">
      <DesignButton onClick={() => void save("project")}><Download size={14}/>{t("Replay project", "回放项目")}</DesignButton>
      <DesignButton onClick={() => void save("test")}>{t("Regression test", "回归测试")}</DesignButton>
      <DesignButton onClick={() => void save("strict")}>{t("Strict test", "严格测试")}</DesignButton>
      {run.draft && <DesignButton onClick={() => void save("patch")}>{t("Policy patch", "策略补丁")}</DesignButton>}
    </div>
    {error && <p role="alert">{error}</p>}
  </>
}

export function PolicyComparison({ run }: { run: Run }) {
  const { t } = useLabels()
  const [diff, show] = useState<{changed: string[]; static: {changed_resources: string[]; possible_consumers: string[]}; before: {Ok: {outcome: string}}; after: {Ok: {outcome: string}}}>()
  const [error, setError] = useState("")
  const [busy, setBusy] = useState(false)
  async function compare() {
    setBusy(true)
    setError("")
    try {
      const body = { domain: run.domain.id, case: run.example.id, pipeline: run.scenario.pipeline, source: run.source, ignoreRecord: run.ignoreRecord }
      // Use the draft run's evidence even when a synthetic row differs from the official recording.
      const base = await (await post("run", { ...body, mode: "replay", runId: run.runId })).json()
      if (!base.runId) throw Error(base.error)
      const result = await (await post("compare", { ...body, runId: base.runId, draft: run.draft, preview: true })).json()
      if (!result.comparison) throw Error(result.error)
      show(result.comparison)
    } catch (e) { setError(String(e)) }
    finally { setBusy(false) }
  }
  return <>
    <DesignButton disabled={busy} onClick={() => void compare()}>{t("Compare draft with original", "对比草稿和原策略")}</DesignButton>
    {error && <p role="alert">{t("Cannot compare", "无法比较")} · {error}</p>}
    {diff && <div>
      <h3>{t("Same input and frozen evidence", "相同输入与冻结观测")}</h3>
      <p>{diff.before.Ok.outcome} → {diff.after.Ok.outcome} · {diff.changed.join(", ") || t("No change", "无变化")}</p>
      <h3>{t("Static impact", "静态影响")}</h3>
      <p>{diff.static.changed_resources.join(", ")} · {diff.static.possible_consumers.join(", ")}</p>
    </div>}
  </>
}
