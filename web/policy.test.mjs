import test from "node:test"
import assert from "node:assert/strict"
import { readFileSync, readdirSync } from "node:fs"
import { createServer } from "vite"
import { expressionLinks, indexPolicy } from "./src/policyIndex.ts"
import { strFromU8, unzipSync } from "fflate"
import { downloadRun, fixture, suite, testCaseZip } from "./src/regression.ts"

const loaded = new Map()

test("the explorer preserves resource YAML and labels exported public contracts separately", async t => {
  const vite = await createServer({
    server: { middlewareMode: true, ws: false, hmr: false, watch: null }, appType: "custom", optimizeDeps: { noDiscovery: true },
  })
  t.after(() => vite.close())
  const { api } = await vite.ssrLoadModule("/src/api.ts")
  const catalog = { revision: "abc", feature_sources: { scores: {} } }
  const source = "# operator notes\nprovider: []\n"
  const files = { "resources.yaml": source }
  t.mock.method(globalThis, "fetch", async () => Response.json({ files, catalog }))
  const read = async () => (await api("/api/v1/sets/risk")).json()
  assert.deepEqual(await read(), files)
  delete files["resources.yaml"]
  const view = await read()
  assert.deepEqual(Object.keys(view), ["cases.json#resource_contracts"])
  assert.match(view["cases.json#resource_contracts"], /^revision: abc/m)
  assert.equal(indexPolicy(view).symbols.get("asset.scores").file, "cases.json#resource_contracts")
})

test("YAML folds cover nested values and unindented lists without hiding siblings", () => {
  const source = [
    "provider:",
    "- driver: sqlite",
    "  feature_sources:",
    "    accounts: {}",
    "  id: primary",
    "- id: secondary",
    "  description: |",
    "    a: literal text",
    "    more text",
    "",
    "# Next section",
    "destinations: {}",
    "",
  ].join("\r\n")
  const file = indexPolicy({ "resources.yaml": source }).files.get("resources.yaml")
  assert.equal(file.source, source)
  assert.deepEqual([...file.folds], [[1, 9], [2, 5], [3, 4], [6, 9], [7, 9]])
})

test("folds keep the widest range for a list item and never span YAML documents", () => {
  const source = "step:\n  - parallel:\n      - id: read\n    next: end\n---\nrule: {id: other}\n"
  const index = indexPolicy({ "policy.yaml": source, "invalid.yaml": "x:\n  y: [" })
  assert.deepEqual([...index.files.get("policy.yaml").folds], [[1, 4], [2, 4]])
  assert.equal(index.files.get("invalid.yaml").folds.size, 0)
})

function domainIndex(domain) {
  if (loaded.has(domain)) return loaded.get(domain)
  const root = "../examples/policies/" + domain + "/"
  const files = Object.fromEntries(readdirSync(root, { recursive: true })
    .filter(f => f.endsWith(".yaml")).map(f => [f, readFileSync(root + f, "utf8")]))
  const config = "../examples/config/" + domain + "/"
  const extra = {
    "resources.yaml": readFileSync(config + "resources.yaml", "utf8"),
  }
  const index = indexPolicy({ ...files, ...extra })
  loaded.set(domain, index)
  return index
}

test("example definitions, references, rows, nested steps and driver filters", () => {
  const idx = domainIndex("risk")
  const excerpt = id => {
    const pos = idx.symbols.get(id)
    assert.ok(pos, id)
    return idx.files.get(pos.file).source.slice(pos.offset).split("\n")[0]
  }
  assert.equal(idx.symbols.get("asset.borrower_profiles").file, "resources.yaml")
  assert.equal(idx.symbols.get("service.borrower_records.credit").file, "resources.yaml")
  assert.match(excerpt("row.table.limits.0"), /^\[/)
  assert.match(excerpt("row.table.limits.2"), /^default:/)
  assert.match(excerpt("row.pipeline.underwrite.4"), /^default:/)
  assert.match(excerpt("row.pipeline.underwrite.3"), /^when:/)
  assert.match(excerpt("set.underwrite.3.debt_pct"), /^debt_pct:/)
  assert.equal(idx.setExpressions.get("set.underwrite.3.debt_pct"), "${feature.debt_percent}")
  assert.match(excerpt("emit.underwrite.4.PREPARE_OFFER"), /^PREPARE_OFFER/)
  assert.match(excerpt("output.pricing.rate"), /^vars.rate/)
  assert.match(excerpt("feature.max_days_late"), /^max_days_late/)
  assert.match(excerpt("step.credit_limit.bureau"), /^bureau/)
  assert.ok(idx.refs.get("step.credit_limit.bureau").some(t => t.file.startsWith("tables/")))
  assert.ok(idx.refs.get("feature.max_days_late").some(t => t.file === "pipelines/underwrite.yaml"))
  assert.ok(idx.dependencies("underwrite").some(d => d.kind === "feature" && d.driver === "sqlite"))
  assert.ok(idx.dependencies("credit_limit").some(d => d.kind === "service" && d.driver === "http"))
  for (const [path, file] of idx.files) {
    assert.equal(file.invalid, false, path)
    for (const token of file.tokens)
      if (token.target) assert.ok(idx.symbols.has(token.target), path + " → " + token.target)
  }
})

test("action links use the declaration, delivery binding or triggering decision row", () => {
  const idx = domainIndex("risk")
  const target = name => {
    const token = [...idx.files.values()].flatMap(file => file.tokens)
      .find(t => t.symbol?.startsWith("emit.") && t.symbol.endsWith("." + name))
    return token?.target
  }
  assert.equal(target("DECLINE_APPLICATION"), "row.pipeline.underwrite.0")
  assert.equal(target("REQUEST_CREDIT_HISTORY"), "row.pipeline.underwrite.1")
  assert.equal(target("PREPARE_OFFER"), "row.pipeline.underwrite.4")
  assert.equal(idx.refs.has("row.pipeline.underwrite.0"), false)
  assert.equal(target("REQUEST_PAYSLIPS"), "action.REQUEST_PAYSLIPS")
  assert.equal(target("COUNT_RENEWAL_REVIEW"), "destination.renewal_review_counter")
})

test("Unified library shows all providers, including nested Docker dependencies", async t => {
  const vite = await createServer({
    server: { middlewareMode: true, ws: false, hmr: false, watch: null }, appType: "custom", optimizeDeps: { noDiscovery: true },
  })
  t.after(() => vite.close())
  const { filterLibrary } = await vite.ssrLoadModule("/src/model.ts")
  const domains = ["risk", "fraud", "security", "agent-governance"].map(id => {
    const { groups } = JSON.parse(readFileSync("../examples/test/" + id + "/cases.json", "utf8"))
    for (const group of groups) {
      group.resources = []
      group.containers = [group.requires_env].flat().filter(Boolean).map(key => key.split("_")[2].toLowerCase())
    }
    return { id, groups }
  })
  const indexes = Object.fromEntries(domains.map(d => [d.id, domainIndex(d.id)]))
  for (const [id, pipeline, operation] of [
    ["security", "check_access", "access_checks.device"],
    ["agent-governance", "prompt_injection", "instruction_scan.inspect"],
    ["fraud", "prepare_payment", "customer_risk.assess"],
  ]) {
    assert.ok(indexes[id].symbols.has("service." + operation), operation)
    assert.ok(indexes[id].dependencies(pipeline).some(d => d.kind === "service" && d.driver === "http"), pipeline)
  }
  const filter = (options, loaded = indexes) => filterLibrary({ domains }, loaded,
    { query: "", driver: "", resource: "", ...options })
  assert.equal(filter({}).count, 118)
  assert.deepEqual(filter({}).drivers, ["clickhouse", "http", "kafka", "memory", "mysql", "neo4j", "postgres", "redis", "risingwave", "sqlite"])
  assert.deepEqual(filter({ resource: "graph" }).drivers, ["neo4j"])
  assert.equal(filter({ query: "PostgreSQL" }).count, 2)
  assert.equal(filter({ query: "Credit bureau lookup on MySQL" }).count, 3)
  assert.equal(filter({ query: "贷前征信初筛" }).count, 3)
  assert.equal(filter({ query: "Model alert" }).count, 1)
  const zh = await vite.ssrLoadModule("/src/zh.ts")
  for (const { groups } of domains) for (const g of groups) {
    assert.ok(zh.scenarios[g.pipeline]?.every(Boolean), g.pipeline)
    assert.doesNotMatch(g.title_en, /Redis|MySQL|ClickHouse|PostgreSQL|RisingWave/)
    for (const c of g.examples) assert.ok(zh.cases[c.id], c.id)
  }
  for (const [driver, count] of Object.entries({ redis: 3, clickhouse: 3, neo4j: 24, mysql: 3, postgres: 2, risingwave: 3 })) {
    assert.equal(filter({ driver }, {}).count, count)
    const result = filter({ driver })
    assert.equal(result.total, 118)
    assert.equal(result.count, count)
    assert.ok(result.domains.every(d => d.groups.every(g => g.scenario.containers.includes(driver))))
  }
})

test("expressions respect literals, scope and ambiguous or malformed definitions", () => {
  assert.deepEqual(expressionLinks('facts.name == "feature.hidden" && results.check.matched', "p").map(t => t.target),
    ["facts.name", "step.p.check"])
  const idx = indexPolicy({ "first.yaml": "rule: {id: same}", "second.yaml": "rule: {id: same}", "bad.yaml": "rule: [" })
  assert.equal(idx.symbols.has("rule.same"), false)
  assert.equal(idx.files.get("bad.yaml").invalid, true)
})

test("regression export preserves input digits, actions and provider operation keys", () => {
  const reply = { call: { kind: "service", id: "records", args: { operation: "check" } }, response: { Ok: true } }
  const record = { as_of: 123, observations: [reply], result: { Ok: {
    outcome: "APPROVE", set: { limit: 10 }, actions: [{ action: "A" }, { action: "A" }],
  } } }
  const json = suite(record, '{"id":9007199254740993}')
  assert.match(json, /9007199254740993/)
  assert.equal(JSON.parse(json).assertions[0].id, "playground_regression")
  assert.deepEqual(JSON.parse(json).assertions[0].required_actions, ["A"])
  assert.deepEqual(fixture(record).responses, { "service.records.check": true })
  record.observations.push({ ...reply, response: { Ok: false } })
  assert.equal(fixture(record), undefined)
})

test("test case ZIP uses preview facts, the selected checks and ordered replay when needed", () => {
  const call = { kind: "lookup", id: "score", binding: "scores", args: { key: { id: 1 } } }
  const record = { as_of: 123, observations: [{ call, response: { Ok: 5 } }],
    result: { Ok: { outcome: "REVIEW", actions: [{ action: "CHECK", params: { n: 5 } }] } },
    trace: [{ event: "rule", path: [], data: { id: "risk", matched: true } }] }
  const run = { record, source: '{"amount":9007199254740993}', domain: { id: "risk" }, example: { id: "sample" } }
  const extract = strict => {
    const files = unzipSync(testCaseZip(run, fixture(record), strict, strict ? "zh-CN" : "en-US"))
    return Object.fromEntries(Object.entries(files).map(([key, bytes]) => [key, strFromU8(bytes)]))
  }
  const basic = extract(false)
  assert.deepEqual(Object.keys(basic).sort(), ["README.md", "fixture.json", "request.json", "suite.json"])
  assert.equal(basic["request.json"], run.source)
  assert.ok(basic["suite.json"].includes(run.source))
  assert.deepEqual(JSON.parse(basic["suite.json"]).assertions[0].required_actions, ["CHECK"])
  assert.deepEqual(JSON.parse(basic["fixture.json"]), fixture(record))
  assert.match(basic["README.md"], /codel verify/)
  const strict = extract(true)
  const assertion = JSON.parse(strict["suite.json"]).assertions[0]
  assert.deepEqual(assertion.exact_decision, record.result.Ok)
  assert.deepEqual(assertion.resource_calls, [call])
  assert.deepEqual(assertion.rule_events, record.trace)
  assert.match(strict["README.md"], /严格校验/)
  record.observations.push({ call, response: { Ok: 6 } })
  const replay = extract(false)
  assert.deepEqual(Object.keys(replay).sort(), ["README.md", "observations.json", "request.json"])
  assert.deepEqual(JSON.parse(replay["observations.json"]), record.observations)
  assert.match(replay["README.md"], /codel explain --as-of 123/)
})

test("provider inventory resolves resources, schema, tables and nested calls", () => {
  const idx = domainIndex("risk")
  assert.equal(idx.drivers.get("provider.scenario_neo4j"), "neo4j")
  assert.ok(idx.schemas.has("asset.borrower_profiles"))
  assert.equal(idx.tables.get("asset.borrower_profiles"), "profiles")
  assert.ok(idx.dependencies("renewal").some(x => x.provider === "provider.scenario_neo4j"))
  assert.ok(idx.dependencies("credit_limit").some(x => x.provider === "provider.scenario_http"))
})

test("what-if replaces only selected JSON tokens and compares scoped condition occurrences", async t => {
  const vite = await createServer({
    server: { middlewareMode: true, ws: false, hmr: false, watch: null }, appType: "custom", optimizeDeps: { noDiscovery: true },
  })
  t.after(() => vite.close())
  const { parameters, variant } = await vite.ssrLoadModule("/src/parameters.ts")
  const { conditions, conditionDiff } = await vite.ssrLoadModule("/src/analysis.ts")
  const source = '{"id":9007199254740993, "items":[{"n":1.2,"enabled":false},null,"x"]}'
  const fields = parameters(source)
  assert.deepEqual(fields.map(f => f.path), ["facts.id", "facts.items[0].n", "facts.items[0].enabled", "facts.items[2]"])
  const edits = { [fields[1].from]: "0", [fields[2].from]: "true", [fields[3].from]: 'a"b' }
  assert.equal(variant(source, fields, edits), '{"id":9007199254740993, "items":[{"n":0,"enabled":true},null,"a\\"b"]}')
  for (const n of ["", "01", "1e999", "-"]) assert.equal(variant(source, fields, { [fields[1].from]: n }), undefined)
  const condition = (id, Ok) => ({ kind: "condition", source: "a > b", scope: [id], result: { Ok } })
  const before = { profile: { events: [
    { kind: "comparison", left: 2, right: 3, operator: "Gt" }, condition("a", false), condition("b", true), condition("a", true),
  ] } }
  const after = { profile: { events: [condition("a", true), condition("a", true), condition("c", false)] } }
  assert.equal(conditions(before)[0].operands.left, 2)
  assert.equal(conditions(before)[1].operands, undefined)
  assert.deepEqual(conditionDiff(before, after).map(d => [d.from, d.to]), [
    ["miss", "hit"], ["hit", undefined], [undefined, "miss"],
  ])
})

test("run exports keep exact numeric tokens from the CLI", () => {
  const recordJson = '{"as_of":1,"result":{"Ok":{"outcome":"APPROVE","set":{"limit":9007199254740993}}},"observations":[]}'
  const run = { domain: {}, scenario: {}, example: {}, recordJson, record: JSON.parse(recordJson) }
  assert.ok(downloadRun(run).includes(recordJson))
  const responseJson = '{"decision":{"outcome":"APPROVE","set":{"limit":9007199254740993}},"trace":{}}'
  const withResponse = downloadRun({ ...run, responseJson })
  assert.ok(withResponse.includes(responseJson))
  assert.deepEqual(JSON.parse(withResponse).response, JSON.parse(responseJson))
  assert.deepEqual(JSON.parse(downloadRun(run)).record, run.record)
  assert.equal(JSON.parse(downloadRun({ ...run, record: undefined })).record, undefined)
})

test("boundary search isolates both loan transitions without crossing failed probes", async () => {
  const { boundaries } = await import("./src/boundaries.ts")
  const seen = new Set()
  const sampled = await boundaries(0, 6000, async n => {
    assert.ok(!seen.has(n))
    seen.add(n)
    return !n ? "" : n <= 2000 ? "APPROVE" : n < 4000 ? "REVIEW" : "DECLINE"
  }, () => {}, () => false)
  assert.ok(seen.size <= 72)
  assert.deepEqual(sampled.map(p => p.n), [0, 1999, 2000, 2001, 2002, 3998, 3999, 4000, 4001])
  assert.equal(sampled[0].boundary, false)
  assert.deepEqual(await boundaries(0, 10, async () => "FAIL", () => {}, () => true), [])
})

test("strict suite preserves actions, reasons and rule scoring, excluding cache events", () => {
  const decision = { outcome: "REVIEW", actions: [{ action: "SHOW", params: { name: "offer" } }],
    reasons: [{ code: "HIGH", visibility: "INTERNAL" }], set: { score: 42 } }
  const trace = [{ event: "reuse" }, { event: "rule", data: { matched: true } }, { event: "score", data: { total: 42 } }]
  const call = { kind: "lookup", id: "inquiries_3m", binding: "credit_bureau_reports", args: { key: { applicant_id: "CUST-123", application_id: 42 } } }
  const assertion = JSON.parse(suite({ result: { Ok: decision }, trace, observations: [{ call }], as_of: 1 }, "{}", true)).assertions[0]
  assert.deepEqual(assertion.exact_decision, decision)
  assert.deepEqual(assertion.rule_events, trace.slice(1))
  assert.deepEqual(assertion.resource_calls, [call])
})
