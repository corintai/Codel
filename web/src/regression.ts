import type { Execution } from "./model"

export function suite(record: Execution, source: string) {
  const { outcome, set, actions } = record.result.Ok
  const assertion = {
    id: "studio_regression", outcome, set,
    required_actions: actions?.length ? [...new Set(actions.map(a => a.action))] : undefined,
  }
  // Copy facts verbatim to preserve integer precision.
  return `{
  "schema_version": 1,
  "as_of": ${record.as_of},
  "facts": ${source},
  "assertions": ${JSON.stringify([assertion], null, 2)}
}`
}

// codel verify accepts one reply per logical provider call. A run with
// conflicting replies for the same key cannot be represented by this format.
export function fixture(record: Execution) {
  const calls: string[] = []
  const responses: Record<string, unknown> = {}
  for (const { call, response } of record.observations) {
    const { kind, id, args } = call
    const operation = kind === "service" && args && typeof args === "object" && "operation" in args
      ? String(args.operation) : undefined
    const key = [kind, id, operation].filter(Boolean).join(".")
    if (!("Ok" in response)) return
    if (Object.hasOwn(responses, key) && JSON.stringify(responses[key]) !== JSON.stringify(response.Ok)) return
    calls.push(key)
    responses[key] = response.Ok
  }
  return { as_of: record.as_of, calls, responses }
}
