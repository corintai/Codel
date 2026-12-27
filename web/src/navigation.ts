import { createContext, useContext } from "react"
import type { Catalog, Run, Selection } from "./model"
import type { Place } from "./policyIndex"

export const tabOrder = ["overview", "request", "raw", "trace", "resources", "actions", "compare"] as const
export type ResultTab = typeof tabOrder[number]
const guides = ["guide", "code", "reference"]
const runtimes = ["cli", "python", "typescript"]

export type Preview = {
  symbol: string; selection?: Selection; run?: Run; place?: Place; references?: string; sample?: string
}
export type Route = {
  selected: Selection
  mode: string
  resultTab: ResultTab
  page?: string // undefined for Playground, "" for Resources, otherwise domain/provider
  group: string
  filterOpen: boolean
  driver: string
  resource: string
  providerFilter: string
  drawer?: "history" | "library"
  guide?: number
  runtime: number
  whatIf: boolean
  preview?: Preview
  runId?: string
  menus: Menus
}

// Only navigation choices belong in links. Never serialize requests, search text,
// edited values, policy source, or container session identifiers.
type Menus = Partial<Record<"kind" | "scope" | "condition" | "filters" | "baseline" | "field", string>>
export const MenuContext = createContext<{ menus: Menus; change: (patch: Menus) => void }>({
  menus: {}, change: () => {},
})
export function useMenu(key: keyof Menus): [string, (value: string) => void] {
  const { menus, change } = useContext(MenuContext)
  return [menus[key] ?? "", value => change({ [key]: value })]
}

function path(selection: Selection) {
  return [selection.domain.id, selection.scenario.pipeline, selection.example.id].map(encodeURIComponent).join("/")
}

export function routeHash(route: Route) {
  const { selected, mode, resultTab, page, preview, menus } = route
  const params = new URLSearchParams()
  const playground = path(selected) + "/" + resultTab
  let url = "#/playground/" + playground
  if (page !== undefined) {
    url = "#/resources" + (page ? "/" + page.split("/").map(encodeURIComponent).join("/") : "")
    if (route.providerFilter) params.set("driver", route.providerFilter)
  } else {
    if (mode === "docker") params.set("mode", mode)
    if (route.runId) params.set("run", route.runId)
    if (route.group !== selected.domain.id) params.set("group", route.group)
    if (route.filterOpen) params.set("filter", "1")
    if (route.resource) params.set("resource", route.resource)
    if (route.driver) params.set("driver", route.driver)
    const view = route.drawer ?? (route.whatIf ? "what-if" : route.guide != null ? guides[route.guide] : undefined)
    if (view) params.set("view", view)
    if (route.guide === 1) params.set("runtime", runtimes[route.runtime])
    const keys: (keyof Menus)[] = []
    if (resultTab === "resources") keys.push("kind")
    if (resultTab === "trace" && menus.filters) keys.push("filters", "scope", "condition")
    if (resultTab === "compare") keys.push("baseline")
    if (route.whatIf) keys.push("field")
    for (const key of keys) if (menus[key]) params.set(key, menus[key])
  }
  if (preview) {
    params.set("policy", preview.symbol)
    if (preview.selection) params.set("context", path(preview.selection))
    if (preview.place) {
      params.set("file", preview.place.file)
      params.set("at", preview.place.offset + "-" + preview.place.end)
    }
    if (preview.references) params.set("refs", preview.references)
    if (preview.sample) params.set("sample", preview.sample)
    if (preview.run) params.set("sourceRun", preview.run.id)
  }
  return url + (params.size ? "?" + params : "")
}

function decode(part: string) {
  try { return decodeURIComponent(part) } catch { return "" }
}

export function readRoute(hash: string, catalog: Catalog, fallback?: Selection & { mode: string }, runs: Run[] = []): Route {
  const [pathname, query] = hash.slice(1).split("?")
  const params = new URLSearchParams(query)
  const get = (key: string) => params.get(key) ?? ""
  const [, section, ...parts] = pathname.split("/")
  const resources = !catalog.origin && section === "resources"
  const [domainId, pipeline, caseId, tab] = section === "playground" ? parts.map(decode) : []
  function resolve(id: string, pipeline: string, caseId: string): Selection | undefined {
    const domain = catalog.domains.find(d => d.id === id)
    const scenario = domain?.groups.find(s => s.pipeline === pipeline && s.examples.some(e => e.id === caseId)) ?? domain?.groups.find(s => s.pipeline === pipeline) ?? domain?.groups[0]
    if (domain && scenario) return { domain, scenario, example: scenario.examples.find(e => e.id === caseId) ?? scenario.examples[0] }
  }
  const domain = catalog.domains[0]
  const scenario = domain.groups.find(s => !s.containers.length)!
  const match = resolve(domainId, pipeline, caseId)
  const selected = match ?? fallback ?? { domain, scenario, example: scenario.examples[0] }
  const mode = catalog.origin ? "local" : selected.scenario.containers.length || get("mode") === "docker"
    ? "docker" : match ? "local" : fallback?.mode ?? "local"
  const provider = parts.map(decode)
  const page = resources ? (catalog.domains.some(d => d.id === provider[0]) && /^provider\.[\w.-]+$/.test(provider[1])
    ? provider.slice(0, 2).join("/") : "") : undefined
  const group = get("group")
  const view = resources ? "" : get("view")
  const guide = guides.indexOf(view)
  const symbol = get("policy")
  let preview: Preview | undefined
  if (symbol) {
    const [id, pipeline, example] = get("context").split("/").map(decode)
    const [offset, end] = get("at").split("-").map(Number)
    const file = get("file")
    preview = {
      symbol, selection: resolve(id, pipeline, example),
      place: file && Number.isSafeInteger(offset) && offset >= 0 && Number.isSafeInteger(end) && end >= offset
        ? { file, offset, end } : undefined,
      references: get("refs"), sample: get("sample"), run: runs.find(r => r.id === get("sourceRun")),
    }
  }
  return {
    selected, mode, page, preview,
    runId: runs.find(r => r.id === get("run") && r.example === selected.example && r.mode === mode)?.id,
    resultTab: tabOrder.find(t => t === tab) ?? "overview",
    group: params.has("group") && (!group || catalog.domains.some(d => d.id === group)) ? group : selected.domain.id,
    driver: resources ? "" : get("driver"), resource: get("resource"), filterOpen: get("filter") === "1",
    providerFilter: resources ? get("driver") : "",
    drawer: view === "library" || view === "history" ? view : undefined,
    whatIf: view === "what-if", guide: guide >= 0 ? guide : undefined,
    runtime: Math.max(0, runtimes.indexOf(get("runtime"))),
    menus: { kind: get("kind"), scope: get("scope"), condition: get("condition"),
      filters: get("filters"), baseline: get("baseline"), field: get("field") },
  }
}
