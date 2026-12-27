import { api } from "./api"
import { createContext, useContext, useEffect, useState, type ReactNode } from "react"
import { ArrowUpRight } from "lucide-react"
import { DesignButton } from "./components/design"
import { useLabels, type Domain, type Run, type TraceEvent } from "./model"
import type { PolicyIndex } from "./policyIndex"

export const PolicyContext = createContext<{
  index?: PolicyIndex
  manage?: (id: string) => void
  open: (symbol: string, run?: Run) => void
}>({ open: () => {} })

export function usePolicies(domains: Domain[], active: string) {
  const [indexes, setIndexes] = useState<Record<string, PolicyIndex>>({})
  const [failed, setFailed] = useState<string[]>([])
  const [version, setVersion] = useState(0)
  useEffect(() => {
    const controller = new AbortController()
    async function load() {
      const { indexPolicy } = await import("./policyIndex")
      for (const { id } of domains) {
        if (controller.signal.aborted) return
        try {
          const response = await api("/api/v1/sets/" + id, { signal: controller.signal })
          if (!response.ok) throw Error()
          const index = indexPolicy(await response.json())
          const entry = domains.find(d => d.id === id)?.entry
          const registry = entry && index.symbols.get("file." + entry)
          if (registry) index.symbols.set("file.registry.yaml", registry)
          if (!controller.signal.aborted) setIndexes(old => ({ ...old, [id]: index }))
        } catch {
          if (!controller.signal.aborted) setFailed(old => [...old, id])
        }
      }
    }
    void load().catch(() => setFailed(domains.map(d => d.id)))
    return () => controller.abort()
  }, [domains, version])
  function refresh() {
    setFailed([])
    setIndexes({})
    setVersion(v => v + 1)
  }
  const unavailable = domains.filter(d => failed.includes(d.id) || indexes[d.id]?.drivers.size === 0)
  return { indexes, index: indexes[active], failed: failed.includes(active), unavailable, refresh }
}

export function Source({ to, children, run, className = "" }: {
  to: string | string[]; children: ReactNode; run?: Run; className?: string
}) {
  const { t } = useLabels()
  const { index, open } = useContext(PolicyContext)
  const key = (Array.isArray(to) ? to : [to]).find(key => index?.symbols.has(key))
  if (!key) return <>{children}</>
  const at = index!.symbols.get(key)!
  return <button type="button" className={"source-link " + className}
    aria-haspopup="dialog" title={t("View source", "查看源码") + " · " + at.file}
    onClick={e => { e.preventDefault(); e.stopPropagation(); open(key, run) }}>
    {children}<ArrowUpRight size={12}/>
  </button>
}

export function Binding({ id }: { id: string }) {
  const { index, manage } = useContext(PolicyContext)
  const { t } = useLabels()
  return <div className="binding-path">
    <Source to={["binding." + id, id]}><code>{id}</code></Source>
    {index?.providers.get(id)?.map(provider =>
      <Source key={provider} to={provider}><code>{provider}</code></Source>)}
    {manage && index?.providers.get(id)?.map(key => <DesignButton key={key} variant="ghost"
      onClick={() => manage(key)}>{t("Manage", "管理资源")}</DesignButton>)}
    {index?.symbols.has(id) && <Source to={id}>{t("Catalog", "资源目录")}</Source>}
  </div>
}

export function traceTarget(trace: TraceEvent[], index: number) {
  const { path, data, event: kind } = trace[index]
  const pipeline = path[0]
  const scope = path.at(-1)
  const id = typeof data === "object" && data ? data.id : data
  if (kind === "rule" || kind === "score" || kind === "veto") return "rule." + id
  if (kind === "observe" || kind === "reuse") return String(data)
  if (kind === "staged") return "state." + data
  if (kind === "skipped" && data == null) return "pipeline." + scope
  if (kind === "service_failed" && data && typeof data === "object" && "step" in data) return `step.${scope}.${data.step}`
  if (kind === "parallel_member" || kind === "step" || kind === "skipped" || kind === "edge")
    return [`step.${scope}.${id}`, `step.${pipeline}.${id}`]
  if (kind === "row") {
    if (!scope) return "row.registry." + id
    if (path.length === 1) {
      const step = trace.slice(0, index).reverse().find(e => e.event === "step" && e.path.at(-1) === scope)
      if (step && trace.slice(index + 1).some(e => e.event === "row" && e.path.at(-1) === scope))
        return [`route.${scope}.${step.data}.${id}`, `step.${scope}.${step.data}`]
      return `row.pipeline.${scope}.${id}`
    }
    if (path.length > 1) return ["ruleset", "table", "pipeline"].map(type => `row.${type}.${scope}.${id}`)
  }
  return scope ? ["pipeline." + scope, "ruleset." + scope, "table." + scope] : "file.registry.yaml"
}

export function Scope({ path }: { path: string[] }) {
  const { label } = useLabels()
  if (!path.length) return <Source to="file.registry.yaml">{label("registry")}</Source>
  return <>{path.map((id, i) =>
    <span key={i}>{i ? " / " : ""}<Source to={["pipeline." + id, "ruleset." + id, "table." + id]}>{id}</Source></span>)}</>
}

export function Expression({ text, pipeline }: { text: string; pipeline: string }) {
  const { index } = useContext(PolicyContext)
  let end = 0
  const parts = index?.expressionLinks(text, pipeline).flatMap(({ start, length, target }) => {
    const before = text.slice(end, start)
    end = start + length
    return [before, <Source key={start} to={target}>{text.slice(start, end)}</Source>]
  })
  return <code>{parts}{text.slice(end)}</code>
}
