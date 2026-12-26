import { strToU8, zipSync } from "fflate"
import type { Execution, Run } from "./model"

// Keep the original CLI record verbatim, including numeric literals.
export function downloadRun(item: Run) {
  const { domain, scenario, example, record, recordJson, responseJson, ...rest } = item
  const metadata = JSON.stringify({ domain: domain.id, pipeline: scenario.pipeline, case: example.id, ...rest }, null, 2)
  if (!record) return metadata
  const raw = recordJson ?? JSON.stringify(record)
  const response = responseJson ? `"response": ${responseJson},` : ""
  return `{${response}"record": ${raw}${metadata === "{}" ? "}" : "," + metadata.slice(1)}`
}

export function suite(record: Execution, source: string, strict = false) {
  const { outcome, set, actions } = record.result.Ok
  const assertion = strict ? {
    id: "playground_regression", exact_decision: record.result.Ok,
    resource_calls: record.observations.map(({ call: { kind, id, binding, args } }) => ({ kind, id, binding, args })),
    rule_events: record.trace.filter(e => ["rule", "score", "veto"].includes(e.event)),
  } : {
    id: "playground_regression", outcome, set,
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

// The request stays verbatim in both files, including integers beyond JS precision.
export function testCaseZip(run: Run, data: ReturnType<typeof fixture>, strict: boolean, language: string) {
  const record = run.record!
  const domain = run.domain.id
  const files: Record<string, string> = { "request.json": run.source }
  if (data) {
    files["suite.json"] = suite(record, run.source, strict)
    files["fixture.json"] = JSON.stringify(data, null, 2)
  } else {
    files["observations.json"] = JSON.stringify(record.observations, null, 2)
  }
  const zh = language === "zh-CN"
  const title = !data ? (zh ? "离线回放" : "Offline replay")
    : strict ? (zh ? "严格校验" : "Strict checks") : (zh ? "基础校验" : "Basic checks")
  const folder = "codel-test-" + run.example.id
  const instructions = zh
    ? `将 ZIP 解压到 Codel 仓库根目录下的 \`${folder}/\`。使用本次测试的策略，在仓库根目录运行以下命令。`
    : `Extract the ZIP into \`${folder}/\` in the Codel repository. Use the policy you tested and run these commands from the repository root.`
  const args = data ? 'verify --suite "$case_dir/suite.json" --fixture "$case_dir/fixture.json"'
    : `explain --as-of ${record.as_of} --facts "$case_dir/request.json" --fixture "$case_dir/observations.json"`
  files["README.md"] = [
    "# " + title, "", instructions, "",
    ...(data ? [zh ? "校验读取 `suite.json` 内的请求。`request.json` 是该请求的单独副本。"
      : "Verification reads the request in `suite.json`. The file `request.json` is a separate copy.", ""] : []),
    "```sh",
    `case_dir="$PWD/${folder}"`,
    `target/debug/codel catalog project --offline < examples/config/${domain}/bindings.yaml > "$case_dir/catalog.json"`,
    `target/debug/codel ${args} --offline --policy examples/policies/${domain} --catalog "$case_dir/catalog.json"`,
    "```", "",
  ].join("\n")
  return zipSync(Object.fromEntries(Object.entries(files).map(([key, text]) => [key, strToU8(text)])))
}
