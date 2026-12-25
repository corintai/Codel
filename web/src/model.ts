import { term } from "./labels"
import { createContext, useContext } from "react"
import * as zh from "./zh"

export type Example = {
  id: string
  name_en: string
  request: object
  expected: Decision
}
export type Scenario = {
  title_en: string
  hint_en: string
  pipeline: string
  source: string
  resources: string[]
  examples: Example[]
  stateful: boolean
}
export type Domain = { id: string; title: string; groups: Scenario[] }
export type Catalog = { version: string; domains: Domain[] }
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
  condition?: string
  reason?: string
  operator?: string
  left?: unknown
  right?: unknown
  result?: { Ok?: boolean; Err?: unknown }
}
export type Execution = {
  facts: Record<string, unknown>
  as_of: number
  revision: string
  result: { Ok: Decision }
  trace: TraceEvent[]
  profile: { events: ProfileEvent[] }
  observations: { call: { id: string; kind: string; binding?: string; operation?: string; args?: unknown }; response: object }[]
}
export type ResponseData = {
  checks: { id: string; passed: boolean | null; outcome: string }[]
  record?: Execution
  error?: string
  failed?: string
}
export type Run = Selection & ResponseData & { id: string; source: string; time: string; status?: number }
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
    domainName: (d: Domain) => t(d.title, zh.domains[d.id]),
    title: (s: Scenario) => t(s.title_en, zh.scenarios[s.pipeline]?.[0]),
    hint: (s: Scenario) => t(s.hint_en, zh.scenarios[s.pipeline]?.[1]),
    name: (c: Example) => t(c.name_en, zh.cases[c.id]),
  }
}

export function searchHaystack(d: Domain, s: Scenario, c: Example) {
  const zhScenario = zh.scenarios[s.pipeline]
  return [
    d.id, d.title, zh.domains[d.id],
    s.pipeline, s.title_en, s.hint_en, zhScenario?.[0], zhScenario?.[1],
    c.id, c.name_en, zh.cases[c.id], c.expected.outcome, term(c.expected.outcome, "zh-CN"), term(c.expected.outcome, "en-US"),
  ].filter(Boolean).join("\n").toLowerCase()
}

// Keep literals intact when formatting. Parsing and reserializing would round large integers.
export function format(source: string) {
  let depth = 0
  let output = ""
  const tokens = source.match(/"(?:\\.|[^"\\])*"|[^\s{}\[\],:"]+|[{}\[\],:]/g) ?? []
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
