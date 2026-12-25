import test from "node:test"
import assert from "node:assert/strict"
import { readFileSync, readdirSync } from "node:fs"
import { execFileSync } from "node:child_process"
import { expressionLinks, indexPolicy } from "./src/policyIndex.ts"
import { fixture, suite } from "./src/regression.ts"

function domainIndex(domain) {
  const root = "../examples/policies/" + domain + "/"
  const files = Object.fromEntries(readdirSync(root, { recursive: true })
    .filter(f => f.endsWith(".yaml")).map(f => [f, readFileSync(root + f, "utf8")]))
  const config = "../examples/config/" + domain + "/"
  const source = readFileSync(config + "bindings.yaml", "utf8")
  const catalog = JSON.parse(readFileSync(config + "catalog.json", "utf8"))
  const extra = JSON.parse(execFileSync(process.execPath, ["bindings.mjs"], { input: JSON.stringify({ source, catalog }) }))
  return indexPolicy({ ...files, ...extra })
}

test("example definitions, references, rows, nested steps and driver filters", () => {
  const idx = domainIndex("risk")
  const excerpt = id => {
    const pos = idx.symbols.get(id)
    assert.ok(pos, id)
    return idx.files.get(pos.file).source.slice(pos.offset).split("\n")[0]
  }
  assert.match(excerpt("row.table.limits.0"), /^\[/)
  assert.match(excerpt("row.table.limits.2"), /^default:/)
  assert.match(excerpt("row.pipeline.underwrite.4"), /^default:/)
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
  assert.deepEqual(JSON.parse(json).assertions[0].required_actions, ["A"])
  assert.deepEqual(fixture(record).responses, { "service.records.check": true })
  record.observations.push({ ...reply, response: { Ok: false } })
  assert.equal(fixture(record), undefined)
})
