import { isResourceView } from "./resourceFiles.ts"
import { isMap, isNode, isScalar, isSeq, LineCounter, parseAllDocuments } from "yaml"

export type Place = { file: string; offset: number; end: number }
export type Token = Place & { style: string; symbol?: string; target?: string; sample?: string }
export type FileInfo = { source: string; tokens: Token[]; names: string[]; invalid: boolean; folds: Map<number, number> }
export type Dependency = { kind: string; driver?: string; provider?: string }
const sections: Record<string, string> = {
  feature_sources: "asset", state_stores: "store", graphs: "graph",
  lists: "list", models: "model", services: "service", destinations: "destination",
}
const calls = new Set(["pipeline", "rule", "ruleset", "service", "model", "state", "graph", "table"])
const definitions = new Set(["pipeline", "rule", "ruleset", "feature", "feature_group", "state", "table", "action"])

// The same step name may occur in several pipelines. Resolve it in the scope
// of the expression, never by looking for a matching word in arbitrary YAML.
export function expressionLinks(text: string, pipeline: string) {
  const parts = []
  const pattern = /"(?:\\.|[^"\\])*"|\b(facts|results|feature|service|model|graph|list|state|vars)\.([A-Za-z_]\w*)((?:\.[A-Za-z_]\w*)*)/g
  for (const match of text.matchAll(pattern)) {
    const [, kind, id, tail] = match
    if (!kind) continue
    const token = kind + "." + id + (kind === "facts" ? tail : "")
    let target = token
    if (["results", "service", "graph", "model"].includes(kind)) target = `step.${pipeline}.${id}`
    if (kind === "vars") target = `output.${pipeline}.${id}`
    parts.push({ start: match.index, length: token.length, target })
  }
  return parts
}

export function indexPolicy(sources: Record<string, string>) {
  const files = new Map<string, FileInfo>()
  const symbols = new Map<string, Place>()
  const refs = new Map<string, Token[]>()
  const edges = new Map<string, Set<string>>()
  const schemas = new Map<string, unknown>()
  const tables = new Map<string, string>()
  const stepCalls = new Map<string, string>()
  const setExpressions = new Map<string, string>()
  const drivers = new Map<string, string>()
  const destinations = new Map<string, string>()
  const providers = new Map<string, string[]>()
  const duplicates = new Set<string>()
  const unscoped = new Map<Token, string>()
  const writes = new Map<Token, string>()
  function define(key: string, at: Place) {
    if (symbols.has(key)) duplicates.add(key)
    else symbols.set(key, at)
  }
  function edge(owner: string, to: string) {
    if (!edges.has(owner)) edges.set(owner, new Set())
    edges.get(owner)!.add(to)
  }
  for (const [file, source] of Object.entries(sources)) {
    const tokens: Token[] = []
    const names: string[] = []
    const lineCounter = new LineCounter()
    const docs = parseAllDocuments(source, { logLevel: "silent", lineCounter })
    const folds = new Map<number, number>()
    files.set(file, { source, tokens, names, folds, invalid: docs.some(d => d.errors.length > 0) })
    // YAML allows a sequence to start in the same column as its parent key.
    // Use inclusive source lines, keeping the outermost range on a shared header.
    function fold(header: unknown, body: unknown) {
      if (!isNode(header) || !header.range || !isNode(body) || !body.range) return
      const start = lineCounter.linePos(header.range[0]).line
      const end = lineCounter.linePos(body.range[1] - 1).line
      if (end > (folds.get(start) ?? start)) folds.set(start, end)
    }
    define("file." + file, { file, offset: 0, end: 0 })
    const resourceView = isResourceView(file)
    function mark(node: unknown, style: string, symbol?: string) {
      if (!isScalar(node) || !node.range) return
      const [offset, end] = node.range
      const token: Token = { file, offset, end, style, symbol }
      tokens.push(token)
      if (symbol) {
        names.push(symbol)
        define(symbol, token)
      }
      return token
    }
    function follow(token: Token | undefined, owner: string, target: string) {
      if (!token) return
      token.target = target
      edge(owner, target)
    }
    function visit(node: unknown, path: string[], owner = "", pipeline = "", row = -1) {
      const field = path.at(-1) ?? ""
      const root = path[0]
      if (isSeq(node)) {
        node.items.forEach((child, i) => {
          fold(child, child)
          const isRow = row === -1 && path.length === 2 && ["decision", "conclusion", "rows"].includes(field)
          if ((isRow || field === "registry") && isNode(child) && child.range) {
            const offset = child.range[0]
            define(`row.${owner || "registry"}.${i}`, { file, offset, end: offset })
          }
          visit(child, path, owner, pipeline, isRow ? i : row)
        })
        return
      }
      if (isMap(node)) {
        const value = (key: string) => String(node.get(key) ?? "")
        const id = value("id")
        if (id && ((path.length === 1 && definitions.has(root)) || (root === "feature_group" && field === "feature"))) {
          const parent = owner
          owner = field + "." + id
          if (field === "pipeline") pipeline = id
          if (parent) edge(owner, parent)
          names.push(value("name"))
        } else if (id && resourceView && path.length === 1 && field === "provider") {
          owner = "provider." + id
          drivers.set(owner, value("driver") || value("type"))
        }
        const step = root === "pipeline" && (field === "step" || field === "parallel")
        if (step && id) {
          for (const kind of calls) {
            if (value(kind)) stepCalls.set(`step.${pipeline}.${id}`, kind + "." + value(kind))
          }
        }
        const routes = node.get("route", true)
        if (step && isSeq(routes)) routes.items.forEach((route, i) => {
          if (isNode(route) && route.range) {
            const offset = route.range[0]
            define(`route.${pipeline}.${id}.${i}`, { file, offset, end: offset })
          }
        })
        if (field === "actions" && node.has("action")) {
          const action = `emit.${pipeline}.${row}.${value("action")}`
          if (value("to")) destinations.set(action, value("to"))
          edge(owner, action)
        }
        for (const pair of node.items) {
          fold(pair.key, pair.value)
          const key = String(pair.key)
          const keyToken = mark(pair.key, "key")
          let childOwner = owner
          if (keyToken && root === "table" && key === "default") {
            const rows = node.get("rows", true)
            if (isSeq(rows)) define(`row.${owner}.${rows.items.length}`, keyToken)
          }
          if (keyToken && field === "set" && key.startsWith("vars.")) writes.set(keyToken, owner)
          if (keyToken && field === "set" && path.at(-2) === "results" && row >= 0) {
            const symbol = `set.${pipeline}.${row}.${key}`
            define(symbol, keyToken)
            const source = value(key)
            if (source.startsWith("${") && source.endsWith("}")) setExpressions.set(symbol, source)
          }
          if (keyToken && root === "fields" && field === "fields") {
            const parts = path.filter((_, i) => i % 2 === 1)
            keyToken.symbol = ["facts", ...parts, key].join(".")
          }
          if (keyToken && resourceView) {
            const kind = sections[field]
            if (kind && (path.length === 1 || path.length === 2)) {
              const resource = kind + "." + key
              childOwner = resource
              keyToken.symbol = resource
              if (isNode(pair.value)) schemas.set(resource, pair.value.toJSON())
              if (owner) providers.set(resource, [owner])
            } else if (field === "operations") {
              keyToken.symbol = owner + "." + key
              edge(keyToken.symbol, owner)
            } else if (field === "fields") {
              keyToken.symbol = owner + "." + key
            }
          }
          if (keyToken?.symbol) {
            define(keyToken.symbol, keyToken)
            names.push(keyToken.symbol)
          }
          if (key === "id" && id && (step || owner === field + "." + id)) {
            const symbol = step ? `step.${pipeline}.${id}` : owner
            mark(pair.value, "id", symbol)
          } else if (key === "action" && field === "actions") {
            const symbol = `emit.${pipeline}.${row}.${value(key)}`
            const at = mark(pair.value, "id", symbol)
            follow(at, symbol, "action." + value(key))
          } else if (step && key === "output" && value(key).startsWith("vars.")) {
            mark(pair.value, "id", "output." + pipeline + "." + value(key).slice(5))
          } else if (resourceView && key === "table") {
            const token = mark(pair.value, "value")
            if (token) token.sample = value(key)
            tables.set(owner, value(key))
          } else {
            visit(pair.value, [...path, key], childOwner, pipeline, row)
          }
        }
        return
      }
      if (!isScalar(node) || !node.range) return
      const value = node.value
      const token = mark(node, typeof value === "string" ? "value" : "number")!
      if (typeof value !== "string") return
      const ref = (target: string) => follow(token, owner, target)
      if (root === "table" && field === "outputs" && value.startsWith("vars.")) writes.set(token, owner)
      else if (root === "import") ref("file." + value)
      else if (resourceView && field === "providers") {
        const dest = owner
        const id = "provider." + value
        providers.set(dest, [...(providers.get(dest) ?? []), id])
        ref(id)
      } else if (resourceView) return
      else if (root === "registry" && field === "pipeline") ref("pipeline." + value)
      else if (root === "ruleset" && field === "rules") ref("rule." + value)
      else if (field === "dependencies") ref("feature." + value)
      else if (field === "from") ref((root === "state" ? "store." : "asset.") + value)
      else if (field === "to" && path.includes("actions")) ref("destination." + value)
      else if (field === "next" && value !== "end") ref(`step.${pipeline}.${value}`)
      else if (calls.has(field) && ["step", "parallel"].includes(path.at(-2) ?? "")) ref(field + "." + value)
      else if (value.includes("${") || path.some(p => ["when", "where", "expression", "inputs", "key", "start"].includes(p))) {
        const raw = source.slice(token.offset, token.end)
        const quote = /^['"]/.test(raw)
        const links = expressionLinks(quote ? raw.slice(1, -1) : raw, pipeline)
        if (!links.length) return
        tokens.pop()
        for (const { start, length, target } of links) {
          const offset = token.offset + start + Number(quote)
          const link: Token = { file, offset, end: offset + length, style: "value" }
          tokens.push(link)
          follow(link, owner, target)
          if (!pipeline && /^(step|output)\.\./.test(target)) unscoped.set(link, owner)
        }
      }
    }
    for (const doc of docs) if (!doc.errors.length) visit(doc.contents, [])
    tokens.sort((a, b) => a.offset - b.offset)
  }
  // A table or rule may be shared. Only infer a caller for unambiguous references.
  const callers = new Map<string, string[]>()
  for (const key of symbols.keys()) {
    if (!key.startsWith("pipeline.")) continue
    const reachable = new Set([key])
    for (const owner of reachable) {
      callers.set(owner, [...(callers.get(owner) ?? []), key.slice(9)])
      for (const child of edges.get(owner) ?? [])
        if (/^(ruleset|rule|table)\./.test(child)) reachable.add(child)
    }
  }
  for (const [token, owner] of unscoped) {
    const ids = callers.get(owner)
    if (ids?.length === 1) token.target = token.target!.replace("..", "." + ids[0] + ".")
  }
  // Use the table output or first writer as the entry point. Other writes
  // appear alongside reads in its reference list.
  const outputs = [...writes].sort(([, a], [, b]) => Number(b.startsWith("table.")) - Number(a.startsWith("table.")))
  for (const [token, owner] of outputs) {
    const name = files.get(token.file)!.source.slice(token.offset, token.end).replace(/['"]/g, "").slice(5)
    const scopes = callers.get(owner) ?? []
    for (const caller of scopes) {
      const id = `output.${caller}.${name}`
      if (!symbols.has(id)) {
        define(id, token)
        if (scopes.length === 1) token.symbol = id
      } else if (scopes.length === 1) token.target = id
    }
  }
  // Child pipelines can set variables for their caller.
  const aliases = new Map<string, string>()
  for (const file of files.values()) {
    for (const token of file.tokens) {
      const target = token.target
      if (!target?.startsWith("output.") || symbols.has(target)) continue
      const [, caller, name] = target.split(".")
      const writers = [...(edges.get("pipeline." + caller) ?? [])].filter(id => id.startsWith("pipeline."))
        .map(id => "output." + id.slice(9) + "." + name)
        .filter(id => symbols.has(id))
      if (writers.length === 1) {
        aliases.set(target, writers[0])
        token.target = writers[0]
      }
    }
  }
  for (const key of duplicates) symbols.delete(key)
  for (const file of files.values()) {
    for (const token of file.tokens) {
      if (token.symbol?.startsWith("emit.") && !symbols.has(token.target!)) {
        const dest = destinations.get(token.symbol)
        if (!dest) {
          // Inline actions have no declaration. Link to the triggering row
          // without counting this navigation shortcut as a policy reference.
          const [, pipeline, row] = token.symbol.split(".")
          const trigger = `row.pipeline.${pipeline}.${row}`
          token.target = symbols.get(trigger)?.file === token.file ? trigger : undefined
          continue
        }
        token.target = "destination." + dest
      }
      if (!token.target || !symbols.has(token.target)) continue
      if (!refs.has(token.target)) refs.set(token.target, [])
      refs.get(token.target)!.push(token)
    }
  }
  function dependencies(pipeline: string): Dependency[] {
    const found: Dependency[] = []
    const visited = new Set(["pipeline." + pipeline])
    for (const id of visited) {
      for (const edge of edges.get(id) ?? []) visited.add(edge)
      const [kind] = id.split(".")
      if (kind === "asset" || kind === "store" || kind === "destination") {
        const resource = { asset: "feature", store: "state", destination: "action" }[kind]!
        for (const provider of providers.get(id) ?? []) found.push({ kind: resource, provider, driver: drivers.get(provider) })
      } else if (calls.has(kind) || ["feature", "list", "emit"].includes(kind)) {
        if (id === "pipeline." + pipeline) continue
        const provider = providers.get(id)?.[0]
        const driver = drivers.get(provider ?? "")
        found.push({ kind: kind === "emit" ? "action" : kind, provider, driver })
      }
    }
    return found
  }
  function resolveExpression(text: string, pipeline: string) {
    return expressionLinks(text, pipeline).map(part => ({ ...part, target: aliases.get(part.target) ?? part.target }))
  }
  return { drivers, schemas, tables, stepCalls, setExpressions, files, symbols, refs, providers, destinations, dependencies, expressionLinks: resolveExpression }
}
export type PolicyIndex = ReturnType<typeof indexPolicy>
