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
  let input: unknown
  try {
    input = JSON.parse(source)
  } catch {
    return { error: "json", edited: true, stale: true }
  }
  if (!input || typeof input !== "object" || Array.isArray(input)) {
    return { error: "object", edited: true, stale: true }
  }
  return {
    error: null,
    edited: !sameValue(input, sample),
    stale: previous !== undefined && source !== previous && !sameValue(input, JSON.parse(previous)),
  }
}

export function isEdited(source: string, sample: object) {
  return checkRequest(source, sample).edited
}
