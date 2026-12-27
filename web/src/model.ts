import { jsonTokens } from "./request"
import { term } from "./labels"
import { createContext, useContext } from "react"
import type { Dependency, PolicyIndex } from "./policyIndex"
import * as zh from "./zh"

export type Example = {
  id: string
  name_en: string
  coverage_name?: string
  request: object
  source?: string
  evidence?: string
  blank?: boolean
  translations?: boolean
  expected?: Decision
}
export type Scenario = {
  translations?: boolean
  title_en: string
  legacy_title?: string
  hint_en: string
  pipeline: string
  source: string
  resources: string[]
  examples: Example[]
  stateful: boolean
  containers: string[]
  kafka: boolean
}
export type Domain = { hasFixture?: boolean; translations?: boolean; entry?: string; input?: string; revision?: string; catalogRevision?: string; id: string; title: string; groups: Scenario[] }
export type Overrides = Record<string, number>
export type FixtureField = { driver: string; metric: string; key: string; value: number; max: number }
export type Catalog = { capabilities?: { live: boolean; simulator?: boolean; canSimulate?: boolean; delivery: boolean }; origin?: string; snapshot?: string; fields: Record<string, FixtureField>; version: string; domains: Domain[] }
export type Selection = { domain: Domain; scenario: Scenario; example: Example }
export type Decision = {
  outcome: string
  set?: Record<string, unknown>
  actions?: { action: string; params?: object }[]
  reasons?: { code: string; visibility: string }[]
}
export type TraceEvent = {
  event: string
  path: string[]
  data:
    | null
    | boolean
    | number
    | string
    | { id: string; matched?: boolean; points?: number; total?: number }
    | Record<string, unknown>
}
export type ProfileEvent = {
  kind: string
  id?: string
  source?: string
  scope?: string[]
  elapsed_us?: number
  step?: string
  condition?: unknown
  reason?: string
  operator?: string
  left?: unknown
  right?: unknown
  result?: { Ok?: boolean; Err?: unknown }
}
export type TraceCondition = {
  row?: number
  skips?: number[]
  expression?: string
  operator?: string
  left?: unknown
  right?: unknown
  result?: boolean
  conditions?: TraceCondition[]
}

export type TraceNode = {
  id?: string
  name?: string
  mode?: string
  kind?: string
  target?: string
  status?: string
  matched?: boolean
  score?: number
  total_score?: number
  vetoed_by?: string
  row?: number
  default?: boolean
  signal?: string
  outcome?: string
  next?: string
  events?: number[]
  skips?: number[]
  conditions?: TraceCondition[]
  steps?: TraceNode[]
  members?: TraceNode[]
  rules?: TraceNode[]
  pipeline?: TraceNode
  ruleset?: TraceNode
  rule?: TraceNode
  route?: TraceNode
  table?: TraceNode
  conclusion?: TraceNode
  decision?: TraceNode
}

export type DecisionResponse = {
  execution_id?: string
  decision: Decision
  trace: {
    pipeline: TraceNode | null
    summary: { rules: { evaluated: number; matched: number; hits: { id: string }[] } }
    revision: string
    as_of: number
    truncated: boolean
  }
}
export type Execution = {
  facts: Record<string, unknown>
  as_of: number
  revision: string
  result: { Ok: Decision }
  trace: TraceEvent[]
  profile: { events: ProfileEvent[]; registry?: TraceNode; pipeline?: TraceNode; truncated?: boolean }
  observations: { call: { id: string; kind: string; binding?: string; operation?: string; args?: unknown }; response: object }[]
}
export type Service = {
  service: string
  state: "starting" | "retrying" | "ready" | "cleaning" | "removed" | "cleanupFailed" | "failed"
  container?: string
  host?: string
  reused?: boolean
  elapsed: number
  timeline?: { state: Service["state"]; elapsed: number }[]
}
export type Progress = {
  services: Service[]
  phase?: "evaluating" | "dispatching" | "verifying"
}
export type ResponseData = {
  ignoreRecord?: boolean
  runId?: string
  evidence?: string
  partial?: Omit<Execution,"result"> & {result: {Err: unknown; Ok?: never}}
  http?: Record<string, object>
  plan?: {action: string; provider: string; params: object}[]
  receipts?: {action: string; provider: string; delivery_id: string; status: string; error?: string; elapsed_us?: number; timestamp_ms?: number; attempts: number}[]
  problem?: "prepare" | "planning" | "startup" | "evaluating" | "dispatching" | "verifying" | "cleanup"
  deliveries?: { topic: string; provider: string; message: { execution_id: string; delivery_id: string } }[]
  checks: { id: string; passed: boolean | null; outcome: string }[]
  usedFixtures?: string[]
  recordJson?: string
  responseJson?: string
  record?: Execution
  error?: string
  failed?: string
}
export type Run = Selection & ResponseData & { replay?: "replay" | "history"; deliveryTest?: boolean; draft?: Record<string, string>; fixtures?: Overrides; mode: string; progress?: Progress; id: string; source: string; time: string; status?: number }
export const pretty = (value: unknown) => JSON.stringify(value, null, 2)

export const Language = createContext("en-US")
export function useLabels() {
  const language = useContext(Language)
  const t = (en: string, cn: string) => language === "zh-CN" && cn ? cn : en
  return {
    language,
    label: (key: string) => term(key, language),
    plural: (count: number, one: string, other: string, cn: string) => t(new Intl.PluralRules(language).select(count) === "one" ? one : other, cn),
    t,
    domainName: (d: Domain) => t(d.title, d.translations === false ? "" : zh.domains[d.id]),
    title: (s: Scenario) => t(s.title_en, s.translations === false ? "" : zh.scenarios[s.pipeline]?.[0]),
    hint: (s: Scenario) => t(s.hint_en, s.translations === false ? "" : zh.scenarios[s.pipeline]?.[1]),
    name: (c: Example) => t(c.name_en, c.translations === false ? "" : zh.cases[c.id]),
  }
}

// A single inventory includes every scenario, regardless of its providers.
export function filterLibrary(catalog: Catalog, indexes: Record<string, PolicyIndex>,
  { query, resource, driver }: { query: string; resource: string; driver: string }) {
  const search = query.trim().toLowerCase()
  const filtered = !!(search || resource || driver)
  const external = new Set<string>()
  const drivers = new Set<string>()
  const resources = new Set<string>()
  let count = 0
  let total = 0
  const domains = catalog.domains.map(domain => {
    const groups = domain.groups.flatMap(scenario => {
      const deps: Dependency[] = indexes[domain.id]?.dependencies(scenario.pipeline)
        ?? scenario.resources.map(kind => ({ kind }))
      // CLI fixture metadata is available even while policy files are loading.
      for (const key of scenario.containers) {
        external.add(key)
        if (!deps.some(d => d.driver === key)) deps.push({ kind: key === "neo4j" ? "graph" : "feature", driver: key })
      }
      if (scenario.kafka && !deps.some(d => d.driver === "kafka")) deps.push({ kind: "action", driver: "kafka" })
      for (const dep of deps) {
        if (!driver || dep.driver === driver) resources.add(dep.kind)
        if (dep.driver && (!resource || dep.kind === resource)) drivers.add(dep.driver)
      }
      total += scenario.examples.filter(e => !e.blank).length
      if ((resource || driver) && !deps.some(d =>
        (!resource || resource === d.kind) && (!driver || driver === d.driver))) return []
      const byProvider = search && deps.some(d => d.driver && [d.driver, term(d.driver, "en-US"), term(d.driver, "zh-CN")]
        .some(name => name.toLowerCase().includes(search)))
      const cases = scenario.examples.filter(c => !search || byProvider || searchHaystack(domain, scenario, c).includes(search))
      count += cases.filter(e => !e.blank).length
      return cases.length ? [{ scenario, cases }] : []
    })
    return { domain, groups }
  }).filter(item => item.groups.length)
  return { domains, drivers: [...drivers].sort(), resources: [...resources].sort(), external, filtered, search, count, total }
}

export function searchHaystack(d: Domain, s: Scenario, c: Example) {
  const zhScenario = s.translations === false ? undefined : zh.scenarios[s.pipeline]
  return [
    d.id, d.title, d.translations === false ? "" : zh.domains[d.id],
    s.pipeline, s.title_en, s.legacy_title, s.hint_en, zhScenario?.[0], zhScenario?.[1],
    c.id, c.name_en, c.coverage_name, c.translations === false ? "" : zh.cases[c.id], c.expected?.outcome ?? "", term(c.expected?.outcome ?? "", "zh-CN"), term(c.expected?.outcome ?? "", "en-US"),
  ].filter(Boolean).join("\n").toLowerCase()
}

// Keep literals intact when formatting. Parsing and reserializing would round large integers.
export function format(source: string) {
  let depth = 0
  let output = ""
  const tokens = jsonTokens(source)
  const newline = () => "\n" + "  ".repeat(depth)
  tokens.forEach((token, index) => {
    if (token === "{" || token === "[") {
      depth++
      output += token + (["}", "]"].includes(tokens[index + 1]) ? "" : newline())
    } else if (token === "}" || token === "]") {
      depth--
      output += (["{", "["].includes(tokens[index - 1]) ? "" : newline()) + token
    } else if (token === ",") output += "," + newline()
    else output += token === ":" ? ": " : token
  })
  return output
}
