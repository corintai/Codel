// Call only after validating the JSON. Preserve literals when formatting
// and checking drafts so the browser does not normalize CLI input.
function jsonTokens(source: string) {
  return source.match(/"(?:\\.|[^"\\])*"|[^\s{}\[\],:"]+|[{}\[\],:]/g) ?? []
}

// Keep literals intact when formatting. Parsing and reserializing would round large integers.
export function formatJson(source: string, inline = false) {
  let depth = 0
  let output = ""
  const tokens = jsonTokens(source)
  const newline = () => inline ? " " : "\n" + "  ".repeat(depth)
  tokens.forEach((token, index) => {
    if (token === "{" || token === "[") {
      depth++
      output += token + (inline || ["}", "]"].includes(tokens[index + 1]) ? "" : newline())
    } else if (token === "}" || token === "]") {
      depth--
      output += (inline || ["{", "["].includes(tokens[index - 1]) ? "" : newline()) + token
    } else if (token === ",") output += "," + newline()
    else output += token === ":" ? ": " : token
  })
  return output
}

// JSON.parse collapses duplicate keys and can round a long numeric token
// before Codel checks its schema. Keep these drafts distinct from a run.
function comparable(source: string) {
  let members = 0
  const value = JSON.parse(source, (_, node) => {
    if (node && typeof node === "object" && !Array.isArray(node)) members += Object.keys(node).length
    return node
  })
  const tokens = jsonTokens(source)
  const sensitive = tokens.some(t => /^-?\d/.test(t) && t.length >= 16 &&
    (!Number.isSafeInteger(Number(t)) || /[.eE]/.test(t))) || tokens.filter(t => t === ":").length !== members
  return { value, exact: sensitive ? tokens.join("") : undefined }
}

// Mirror examples.test.contracts.equal for JSON values. Objects ignore member
// order, arrays retain their order, and booleans stay distinct from numbers.
export function sameValue(a: unknown, b: unknown): boolean {
  if (a === b) return true
  if (a === null || b === null || typeof a !== "object" || typeof b !== "object") return false
  if (Array.isArray(a) !== Array.isArray(b)) return false
  const entries = Object.entries(a)
  return entries.length === Object.keys(b).length &&
    entries.every(([key, value]) => Object.hasOwn(b, key) && sameValue(value, (b as Record<string, unknown>)[key]))
}

export function checkRequest(source: string, sample: object, previous?: string) {
  let parsed
  try {
    parsed = comparable(source)
  } catch {
    return { error: "json", edited: true, stale: true }
  }
  const { value: input, exact } = parsed
  if (!input || typeof input !== "object" || Array.isArray(input)) {
    return { error: "object", edited: true, stale: true }
  }
  let stale = previous !== undefined && source !== previous
  if (stale && previous !== undefined) {
    try {
      const before = comparable(previous)
      stale = exact !== before.exact || !sameValue(input, before.value)
    } catch { /* Invalid previous draft. */ }
  }
  return {
    error: null,
    edited: exact !== undefined || !sameValue(input, sample),
    stale,
  }
}

export function isEdited(source: string, sample: object) {
  return checkRequest(source, sample).edited
}
