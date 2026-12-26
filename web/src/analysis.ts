import { useLabels, type ResponseData, type Execution } from "./model"

export const operators: Record<string, string> = {
  Ge: "≥", Gt: ">", Le: "≤", Lt: "<", Ne: "≠", Eq: "=", In: "in", NotIn: "not in",
}

// Comparisons have no scope of their own. Only attach adjacent evidence,
// and keep repeated evaluations of the same expression distinct.
export function conditions(record: Execution | NonNullable<ResponseData["partial"]>) {
  const occurrences = new Map<string, number>()
  return record.profile.events.flatMap((event, i, events) => {
    if (event.kind !== "condition") return []
    const path = event.scope ?? []
    const key = JSON.stringify([path, event.source])
    const count = occurrences.get(key) ?? 0
    occurrences.set(key, count + 1)
    const prev = events[i - 1]
    const operands = prev?.kind === "comparison" ? prev : undefined
    const result = event.result?.Ok
    return [{ ...event, key: key + count, path, operands, result,
      error: event.result?.Err, status: result == null ? "error" : result ? "hit" : "miss" }]
  })
}

export function conditionDiff(before: Execution, after: Execution) {
  const base = new Map(conditions(before).map(c => [c.key, c]))
  const next = new Map(conditions(after).map(c => [c.key, c]))
  return Array.from(new Set([...base.keys(), ...next.keys()])).flatMap(key => {
    const a = base.get(key), b = next.get(key)
    if (a?.status === b?.status) return []
    return [{ condition: (a ?? b)!, from: a?.status, to: b?.status, previous: a?.operands, current: b?.operands }]
  })
}

export function useStatus() {
  const { t } = useLabels()
  const names: Record<string,string> = {
    hit: t("Met", "满足"), miss: t("Unmet", "未满足"), error: t("Error", "错误"), skip: t("Skipped", "跳过"),
  }
  return (key?: string) => key ? names[key] : t("Not evaluated", "未求值")
}
