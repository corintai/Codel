import type { Catalog, Overrides, Run, Selection } from "./model"

const key = "codel.playground.tab.v1"
type Workspace = Selection & { mode: string; source: string; fixtures: Overrides; run?: Run; history: Run[] }

function ref({ domain, scenario, example }: Selection) {
  return { domain: domain.id, scenario: scenario.pipeline, example: example.id }
}

function pack(item: Run) {
  const { record, ...data } = item
  return { ...data, ...ref(item), recordJson: item.recordJson ?? JSON.stringify(record) }
}

export function saveTab(state?: Workspace) {
  try {
    if (!state) sessionStorage.removeItem(key)
    else sessionStorage.setItem(key, JSON.stringify({
      ...state, ...ref(state), history: state.history.map(pack),
      run: state.run && !state.history.includes(state.run) ? pack(state.run) : undefined,
      current: state.run?.id,
    }))
    return true
  } catch {
    // Never leave a stale snapshot, especially after clearing the history.
    try { sessionStorage.removeItem(key) } catch { /* Storage may be disabled. */ }
    return false
  }
}

export function readTab(catalog: Catalog): Workspace | undefined {
  function resolve(ids: ReturnType<typeof ref>): Selection {
    const domain = catalog.domains.find(d => d.id === ids.domain)
    const scenario = domain?.groups.find(s => s.pipeline === ids.scenario)
    const example = scenario?.examples.find(c => c.id === ids.example)
    if (!domain || !scenario || !example) throw Error()
    return { domain, scenario, example }
  }
  function validate(data: { mode: string; source: string; fixtures?: Overrides }, selection: Selection) {
    if (!["local", "docker"].includes(data.mode) || typeof data.source !== "string" ||
        (data.mode === "local" && selection.scenario.containers.length) ||
        !data.fixtures || typeof data.fixtures !== "object" || Array.isArray(data.fixtures) ||
        Object.entries(data.fixtures).some(([k, v]) => !Object.hasOwn(catalog.fields, k) ||
          !Number.isInteger(v) || v < 0 || v > catalog.fields[k].max)) throw Error()
  }
  function unpack(data: ReturnType<typeof pack>): Run {
    const selection = resolve(data)
    validate(data, selection)
    const record = data.recordJson === undefined ? undefined : JSON.parse(data.recordJson)
    if (data.responseJson !== undefined) {
      if (!record || typeof data.responseJson !== "string") throw Error()
      const response = JSON.parse(data.responseJson)
      if (response?.decision?.outcome !== record?.result?.Ok?.outcome ||
          response?.trace?.revision !== record.revision || response.trace.as_of !== record.as_of ||
          !Array.isArray(response.trace.summary?.rules?.hits)) throw Error()
    }
    if (typeof data.id !== "string" || !Array.isArray(data.checks) ||
        data.checks.some(check => !selection.scenario.examples.some(e => e.id === check.id)) ||
        (record !== undefined && (typeof record?.result?.Ok?.outcome !== "string" ||
          typeof record.revision !== "string" || !record.facts || !Array.isArray(record.trace) ||
          !Array.isArray(record.profile?.events) || !Array.isArray(record.observations)))) throw Error()
    return { ...data, ...selection, record }
  }
  try {
    const raw = sessionStorage.getItem(key)
    if (!raw) return
    const data = JSON.parse(raw)
    const selected = resolve(data)
    validate(data, selected)
    if (!Array.isArray(data.history) || data.history.length > 20) throw Error()
    const history: Run[] = data.history.map(unpack)
    const run = data.run ? unpack(data.run) : history.find(r => r.id === data.current)
    if (run && (run.example !== selected.example || run.mode !== data.mode)) throw Error()
    return { ...selected, source: data.source, mode: data.mode, fixtures: data.fixtures, history, run }
  } catch {
    saveTab()
  }
}
