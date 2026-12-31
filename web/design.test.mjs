import assert from "node:assert/strict"
import { readFileSync, readdirSync } from "node:fs"
import test from "node:test"
import { createElement as h } from "react"
import { renderToStaticMarkup } from "react-dom/server"
import { createServer } from "vite"
import { skippedEvent } from "./src/labels.ts"
import { formatDateTime } from "./src/utils/dateTimeFormat.ts"
import { scenarioNotes } from "./src/scenarioNotes.ts"
import { readRoute, routeHash, tabOrder } from "./src/navigation.ts"
import { readTab, saveTab } from "./src/tabState.ts"
import { cases, scenarios } from "./src/zh.ts"

test("both run modes have Chinese scenario names, hints and case names", () => {
  for (const name of ["risk", "fraud", "security", "agent-governance"]) {
    const groups = JSON.parse(readFileSync("../examples/test/" + name + "/cases.json", "utf8")).groups
    for (const group of groups) {
      assert.ok(scenarioNotes[group.pipeline]?.[0] && scenarioNotes[group.pipeline][1], group.pipeline)
      assert.ok(scenarios[group.pipeline]?.[0] && scenarios[group.pipeline][1], group.pipeline)
      for (const example of group.examples) assert.ok(cases[example.id], example.id)
    }
  }
})

test("Docker streams preserve service history and reject incomplete results", async t => {
  const vite = await createServer({
    server: { middlewareMode: true, ws: false, hmr: false, watch: null }, appType: "custom", optimizeDeps: { noDiscovery: true },
  })
  t.after(() => vite.close())
  const { readJob, RunProgress } = await vite.ssrLoadModule("/src/DockerStatus.tsx")
  const { Language } = await vite.ssrLoadModule("/src/model.ts")
  const progressText = (progress, value = "en-US") =>
    renderToStaticMarkup(h(Language.Provider, { value }, h(RunProgress, { progress })))
  const mysql = []
  await readJob(new Response([
    { service: "mysql", state: "colima", elapsed: 0 },
    { service: "mysql", state: "pulling", image: "mysql:8.4", elapsed: 2 },
    { service: "mysql", state: "pulling", elapsed: 3, download: { current: 1000000, total: null, layers: 4, complete: 1 } },
    { service: "mysql", state: "pulling", elapsed: 4, download: { current: 125000000, total: 500000000, layers: 4, complete: 2 } },
    { service: "mysql", state: "starting", elapsed: 25 },
    { result: {} },
  ].map(event => JSON.stringify(event) + "\n").join("")), value => mysql.push(value))
  assert.match(progressText(mysql[0]), /Starting Colima/)
  assert.match(progressText(mysql[1]), /Downloading the MySQL image.*mysql:8.4/)
  assert.match(progressText(mysql[1], "zh-CN"), /正在下载 MySQL 镜像/)
  assert.match(progressText(mysql[1]), /Checking image size/)
  assert.match(progressText(mysql[2], "zh-CN"), /已接收 1.0 MB.*已完成 1\/4 层/)
  assert.doesNotMatch(progressText(mysql[2]), /value=|%/)
  assert.match(progressText(mysql[3]), /<progress .*value="25".*125.0 MB \/ 500.0 MB.*25%/)
  assert.match(progressText(mysql[3], "zh-CN"), /镜像下载进度/)
  assert.equal(mysql[3].services[0].timeline.length, 2)
  assert.equal(mysql[4].services[0].download, undefined)
  assert.match(progressText(mysql[4]), /Starting MySQL/)
  assert.doesNotMatch(progressText(mysql[4]), /Downloading|mysql:8.4|<progress/)
  const chunks = [
    '{"service":"kaf', 'ka","state":"ready","host":"127.0.0.1:12345","elapsed":4}\n{"phase":"verifying"}\n',
    '{"service":"kafka","state":"removed","elapsed":6}\n{"result":{"deliveries":[]}}\n',
  ]
  const stream = new ReadableStream({
    start(controller) {
      for (const chunk of chunks) controller.enqueue(new TextEncoder().encode(chunk))
      controller.close()
    },
  })
  const states = []
  const result = await readJob(new Response(stream), value => states.push(value))
  assert.equal(states[0].services[0].state, "ready")
  assert.equal(states[1].phase, "verifying")
  assert.equal(result.progress.services[0].host, "127.0.0.1:12345")
  assert.deepEqual(result.progress.services[0].timeline.map(s => s.state), ["ready", "removed"])
  await assert.rejects(readJob(new Response(""), () => {}), /Incomplete Docker run/)
})

test("shared controls expose local labels, status and keyboard semantics", async t => {
  const vite = await createServer({
    server: { middlewareMode: true, ws: false, hmr: false, watch: null }, appType: "custom", optimizeDeps: { noDiscovery: true },
  })
  t.after(() => vite.close())
  const { DesignAlert, DesignBadge, DesignButton, DesignTabs } = await vite.ssrLoadModule("/src/components/design.tsx")
  const { Language } = await vite.ssrLoadModule("/src/model.ts")
  const render = (component, props, lang = "en-US") =>
    renderToStaticMarkup(h(Language.Provider, { value: lang }, h(component, props)))
  const { SetupInstructions } = await vite.ssrLoadModule("/src/DockerStatus.tsx")
  for (const [issue, command] of [["colima-docker", "colima docker"], ["colima", "colima"], ["docker-cli", "docker"]]) {
    const instructions = render(SetupInstructions, { issue })
    assert.ok(instructions.includes("<code>brew install " + command + "</code>"))
    assert.match(instructions, /Copy install command/)
  }
  assert.match(render(SetupInstructions, { issue: "colima" }, "zh-CN"), /请先安装 Colima/)
  assert.doesNotMatch(render(SetupInstructions, { issue: "docker" }), /Colima|brew/)
  assert.doesNotMatch(render(SetupInstructions, { issue: "start-docker" }), /Install|Colima|brew/)
  assert.match(render(DesignButton, { disabled: true, variant: "primary" }), /disabled=""/)
  assert.match(render(DesignAlert, { danger: true }), /role="alert"/)
  assert.match(render(DesignAlert, {}), /role="status"/)
  for (const [value, tone, en, zh] of [
    ["APPROVE", "success", "Approved", "通过"], ["REVIEW", "warning", "Review", "人工复核"],
    ["DECLINE", "danger", "Declined", "拒绝"], ["HOLD", "info", "On hold", "暂缓"],
  ]) {
    assert.ok(render(DesignBadge, { value }).includes('data-tone="' + tone + '">' + en))
    assert.ok(render(DesignBadge, { value }, "zh-CN").includes(">" + zh + "<"))
  }
  const { Trace, isDecisionEvent } = await vite.ssrLoadModule("/src/Trace.tsx")
  const { ResponseViewer } = await vite.ssrLoadModule("/src/Editor.tsx")
  const { JsonSnippet } = await vite.ssrLoadModule("/src/components/Json.tsx")
  const { JsonValue } = await vite.ssrLoadModule("/src/components/JsonView.tsx")
  const record = {
    profile: { events: [{ kind: "condition", scope: ["login"], result: { Ok: false } }] },
    trace: [{ path: ["login"], event: "skipped", data: null }], result: { Ok: { outcome: "HOLD" } },
  }
  // Historical runs can lack the detailed pipeline tree.
  assert.match(render(Trace, { record }), /Unmet/)
  assert.match(render(Trace, { record }, "zh-CN"), /流程前置条件不满足/)
  const path = ["credit", "risk"]
  const scoring = {
    trace: [
      { path, event: "observe", data: "feature.internal" },
      { path, event: "rule", data: { id: "late", matched: true } },
      { path, event: "reuse", data: "feature.internal" },
      { path, event: "assigned", data: { "vars.risk": 45 } },
      { path, event: "score", data: { id: "late", points: 45, total: 80 } },
      { path, event: "staged", data: "internal_write" },
      { path: [], event: "commit", data: true },
    ],
    profile: {
      events: [{ kind: "rule", id: "late", scope: path, elapsed_us: 14 }],
      pipeline: { id: "credit", steps: [{ id: "check", ruleset: { id: "risk", total_score: 80, rules: [
        { id: "late", matched: true, events: [0, 1, 2, 3, 4, 5], conditions: [{ operator: "all", result: true, conditions: [
          { expression: "facts.late >= 2", left: 3, right: 2, operator: ">=", result: true },
        ] }] },
        { id: "short", matched: false, conditions: [{ expression: "facts.short", result: false }] },
      ] } }], decision: { outcome: "DECLINE" } },
    },
  }
  const tree = render(Trace, { record: scoring })
  assert.doesNotMatch(tree, /<details>/, "Unmatched rules start expanded")
  assert.match(tree, /credit.*check.*risk.*Total 80.*late.*\+45 → 80.*Matched.*all.*facts.late.*3<\/span> &gt;= <span class="json-literal">2.*→ .*true.*vars.risk = <span class="json-literal">45.*short.*Not matched.*DECLINE/)
  assert.deepEqual(scoring.trace.filter(isDecisionEvent).map(e => e.event), ["rule", "assigned", "score"])
  const diagnostics = /Additional events|其他事件|feature\.internal|internal_write|Commit|提交|µs|Δ/
  assert.doesNotMatch(tree, diagnostics)
  assert.doesNotMatch(render(Trace, { record: scoring }, "zh-CN"), diagnostics)
  assert.equal(tree.match(/facts.late/g)?.length, 1)
  assert.match(render(Trace, { record: scoring }, "zh-CN"), /规则集.*总分 80.*命中.*未命中/)
  scoring.profile.truncated = true
  assert.match(render(Trace, { record: scoring }), /Tree limit reached.*late.*45 → 80/)
  assert.doesNotMatch(render(Trace, { record: scoring }), diagnostics)
  const agent = {
    trace: [],
    profile: { events: [], pipeline: {
      id: "agent_tool", name: "Outbound content review", status: "COMPLETED",
      decision: { outcome: "REVIEW" },
      steps: [{ id: "scan", kind: "service", target: "outbound_scan.inspect", status: "COMPLETED",
        conditions: [{ operator: "all", result: false, conditions: [
          { expression: "facts.ready", result: true },
          { expression: "facts.blocked == false", operator: "==", left: true, right: false, result: false },
        ] }],
      }],
    } },
  }
  for (const lang of ["en-US", "zh-CN"]) {
    const html = render(Trace, { record: agent }, lang)
    assert.match(html, />Pipeline<.*agent_tool.*<small>Outbound content review<.*>REVIEW<.*>Step<.*scan.*<small>service · outbound_scan.inspect<.*>COMPLETED</)
    assert.match(html, />all<.*>false<.*facts.ready.*>true<.*facts.blocked == false.*true<\/span> == <span class="json-literal">false.* → .*data-state="miss"[^>]*>false</)
    assert.equal(html.match(/class="trace-values"/g)?.length, 1)
  }
  for (const [outcome, tone] of Object.entries({
    REVIEW: "warning", DECLINE: "danger", APPROVE: "success", PASS: "success", HOLD: "info",
  })) {
    const pipeline = { ...agent.profile.pipeline, decision: { outcome } }
    const html = render(Trace, { record: { trace: [], profile: { events: [], pipeline } } })
    // The pipeline summary and its decision should match the verdict color.
    assert.equal(html.split(`data-tone="${tone}">${outcome}</code>`).length - 1, 2)
    assert.match(html, /data-tone="neutral">COMPLETED</)
  }
  const loan = {
    trace: [], result: { Ok: { outcome: "REVIEW", set: { debt_pct: 40.01 }, actions: [{ action: "VERIFY_INCOME" }] } },
    profile: {
      events: [{ kind: "skip", reason: "short_circuit", condition: "feature.credit_points < 700" }],
      registry: { row: 0, default: true, next: "underwrite" },
      pipeline: { id: "underwrite", decision: { row: 3, outcome: "REVIEW", conditions: [
        { row: 0, expression: "feature.max_days_late >= 30", result: false },
        { row: 1, operator: "any", result: false, conditions: [{ expression: "feature.credit_points == null", result: false }] },
        { row: 2, expression: "feature.monthly_total * 100 >= facts.income * 60", result: false },
        { row: 3, operator: "any", result: true, skips: [0], conditions: [
          { expression: "(feature.monthly_total * 100) > (facts.income * 40)", result: true, left: 400100, operator: ">", right: 400000 },
        ] },
      ] } },
    },
  }
  const loanTrace = render(Trace, { record: loan })
  assert.equal(loanTrace.match(/<details>/g)?.length, 1, "Only the registry starts collapsed")
  assert.match(loanTrace, /<details><summary[^>]*>.*?Registry.*?<\/summary>/)
  const attempts = loanTrace.split(">Decision</strong>")
  assert.equal(attempts.length, 5)
  assert.match(attempts[1], /#1.*Not matched.*max_days_late/)
  assert.match(attempts[2], /#2.*Not matched.*credit_points == null/)
  assert.match(attempts[3], /#3.*Not matched.*income \* 60/)
  assert.match(attempts[4], /#4.*REVIEW.*any.*400100.*400000.*true.*credit_points &lt; 700.*Skipped.*debt_pct.*40.01.*VERIFY_INCOME/)
  assert.doesNotMatch(attempts[4], /max_days_late|income \* 60|Skipped checks/)
  const fallback = { row: 1, default: true, outcome: "PASS", conditions: [{ expression: "facts.x", result: false }] }
  const prior = render(Trace, { record: { trace: [], result: { Ok: { outcome: "PASS" } },
    profile: { events: [], pipeline: { id: "old", decision: fallback } } } })
  assert.match(prior, /#1.*Not matched.*facts.x.*#2.*Default.*PASS/)
  const viewer = render(ResponseViewer, { source: "{}", label: "Raw JSON", fold: "Fold", expand: "Expand" })
  assert.equal(viewer.match(/design-button ghost/g)?.length, 2)
  const request = render(ResponseViewer, { source: "{}", label: "Request JSON", fold: "Fold", expand: "Expand",
    compact: true, children: h(DesignButton, { variant: "ghost" }, "Copy") })
  assert.match(request, /role="group" aria-label="Request JSON"/)
  assert.match(request, />Expand<.*>Fold<.*>Copy</)
  const numbered = render(JsonSnippet, { source: '{\n  "status": 200\n}' })
  assert.ok(numbered.includes('data-lines="1\n2\n3"'))
  const snippet = render(JsonSnippet, { source: '{"id": 9007199254740993, "text": "<tag>", "ok": true}' })
  assert.match(snippet, /class="json-key">&quot;id&quot;/)
  assert.match(snippet, /class="json-literal">9007199254740993</)
  assert.match(snippet, /class="json-string">&quot;&lt;tag&gt;&quot;/)
  assert.match(snippet, /class="json-literal">true</)
  const inline = render(JsonValue, { value: [{ ok: true, name: "<test>" }] }, "zh-CN")
  assert.match(inline, /aria-expanded="true" aria-label="折叠 JSON"/)
  assert.match(inline, /class="json-key">&quot;ok&quot;.*class="json-literal">true/)
  assert.match(inline, /class="json-string">&quot;&lt;test&gt;&quot;/)
  assert.doesNotMatch(render(JsonValue, { value: false }), /button/)
  assert.equal(render(JsonValue, { value: undefined }), "—")
  const { Changes } = await vite.ssrLoadModule("/src/WhatIf.tsx")
  const after = { ...record, result: { Ok: { outcome: "HOLD", set: { limit: 1 }, actions: [], reasons: [] } } }
  const changes = render(Changes, { before: record, after }, "zh-CN")
  for (const title of ["输出字段", "动作", "决策原因"]) assert.ok(changes.includes(title))
  const { Resources } = await vite.ssrLoadModule("/src/Result.tsx")
  const writes = [{ id: "calls", from: "agent_counters" }, { id: "strikes", from: "author_counters" }]
  const observations = [{ call: { kind: "commit", id: "", binding: "", args: writes }, response: { Ok: true } }]
  const calls = render(Resources, { record: { ...record, observations } })
  for (const write of writes) {
    assert.ok(calls.includes("state." + write.id))
    assert.ok(calls.includes("store." + write.from))
  }
  const tabs = render(DesignTabs, { id: "result", tabs: [["A"], ["B"]], value: 1, label: "Details" })
  assert.equal(tabs.match(/tabindex="0"/gi).length, 1)
  assert.match(tabs, /aria-selected="true"[^>]*>B/)
})

test("action summaries show delivery status without exposing parameters or providers", async t => {
  const vite = await createServer({
    server: { middlewareMode: true, ws: false, hmr: false, watch: null }, appType: "custom", optimizeDeps: { noDiscovery: true },
  })
  t.after(() => vite.close())
  const { ActionSummary } = await vite.ssrLoadModule("/src/Actions.tsx")
  const { Language } = await vite.ssrLoadModule("/src/model.ts")
  const action = "LOG_TOOL_CALL"
  const actions = [{ action, params: { risk: 0.08 } }]
  const plan = ["provider_one", "provider_two"].map(provider => ({ action, provider }))
  const receipts = plan.map((target, i) => ({ ...target, delivery_id: String(i), status: "SUCCEEDED" }))
  const render = (run, value = "en-US") =>
    renderToStaticMarkup(h(Language.Provider, { value }, h(ActionSummary, { run, actions, open() {} })))
  assert.match(render({}), /Intent only/)
  const preview = render({ plan, mode: "local" })
  assert.match(preview, /LOG_TOOL_CALL.*Preview/)
  assert.doesNotMatch(preview, /provider_one|provider_two|risk|0\.08/)
  assert.match(render({ plan, mode: "docker" }), /Unconfirmed/)
  assert.match(render({ plan, receipts }), /Delivered/)
  assert.match(render({ plan, receipts: receipts.slice(0, 1), mode: "docker" }, "zh-CN"), /部分投递/)
  assert.match(render({ plan, receipts, deliveries: receipts.map(message => ({ message })) }), /Verified/)
  assert.match(render({ plan, receipts: receipts.map(r => ({ ...r, status: "FAILED" })) }), /Failed/)
})

test("timestamps use the same local date and 24-hour clock in both languages", () => {
  assert.equal(formatDateTime(new Date(2026, 0, 2, 4, 5, 6)), "2026-01-02 04:05:06")
  assert.equal(formatDateTime(Number.NaN), "—")
})

test("business styles use theme tokens and both themes define the same palette", () => {
  const css = readFileSync("src/tokens.css", "utf8")
  const [light, dark] = css.split('html[data-theme="dark"]')
  const keys = text => [...text.matchAll(/(--cc-[\w-]+):/g)].map(m => m[1]).sort()
  assert.ok(keys(light).length > 0)
  assert.deepEqual(keys(light), keys(dark))
  for (const path of readdirSync("src", { recursive: true })) {
    if (!/\.(tsx|css)$/.test(path) || path === "tokens.css") continue
    const source = readFileSync("src/" + path, "utf8")
    assert.doesNotMatch(source, /#[0-9a-f]{3,8}\b/i, path)
    for (const [, name] of source.matchAll(/var\((--cc-[\w-]+)\)/g))
      assert.ok(keys(light).includes(name), path + " references " + name)
  }
})

test("optional tab restoration reuses catalog objects, keeps exact records and handles missing storage", t => {
  const items = new Map()
  const original = Object.getOwnPropertyDescriptor(globalThis, "sessionStorage")
  t.after(() => {
    if (original) Object.defineProperty(globalThis, "sessionStorage", original)
    else delete globalThis.sessionStorage
  })
  const storage = {
    setItem: (key, value) => items.set(key, value),
    getItem: key => items.get(key),
    removeItem: key => items.delete(key),
  }
  Object.defineProperty(globalThis, "sessionStorage", { value: storage, configurable: true })
  const example = { id: "example" }
  const scenario = { pipeline: "pipeline", examples: [example], containers: [] }
  const domain = { id: "domain", groups: [scenario] }
  const catalog = { domains: [domain], fields: { score: { max: 100 } } }
  const state = { domain, scenario, example, mode: "local", source: "{}", fixtures: { score: 5 } }
  const run = { ...state, id: "1", checks: [],
    responseJson: '{"decision":{"outcome":"HOLD"},"trace":{"revision":"r","summary":{"rules":{"hits":[]}}}}',
    recordJson:
    '{"facts":{"n":9007199254740993},"result":{"Ok":{"outcome":"HOLD"}},"revision":"r","trace":[],"profile":{"events":[]},"observations":[]}' }
  assert.equal(readTab(catalog), undefined)
  assert.ok(saveTab({ ...state, run, history: [run] }))
  const loaded = readTab(catalog)
  assert.equal(loaded.run, loaded.history[0])
  assert.equal(loaded.run.example, example)
  assert.equal(loaded.run.recordJson, run.recordJson)
  assert.equal(loaded.run.responseJson, run.responseJson)
  assert.equal(loaded.fixtures.score, 5)
  assert.ok(saveTab({ ...state, run, history: [] }))
  assert.equal(readTab(catalog).run.id, "1")
  for (const damaged of [{ checks: null }, { checks: [{ id: "removed" }] }, { recordJson: "{}" }, { responseJson: "{}" },
      { fixtures: { score: -1 } }, { mode: "docker" }]) {
    assert.ok(saveTab({ ...state, run: { ...run, ...damaged }, history: [] }))
    assert.equal(readTab(catalog), undefined)
    assert.equal(items.size, 0)
  }
  assert.ok(saveTab())
  assert.equal(items.size, 0)
  storage.setItem = () => { throw Error("Quota") }
  assert.equal(saveTab({ ...state, run, history: [] }), false)
  assert.equal(readTab(catalog), undefined)
})

test("skips identify the guarded step or short-circuited operand in either language", () => {
  for (const i of [0, 1]) {
    const t = (...words) => words[i]
    const guard = skippedEvent({ reason: "guard_false", step: "check" }, t)
    assert.equal(guard.subject, "check")
    assert.equal(guard.reason, t("Step guard was false.", "步骤前置条件不满足。"))
    const skipped = skippedEvent({ reason: "short_circuit", operator: "And" }, t)
    assert.ok(skipped.subject.includes(t("Right operand", "右侧操作数")))
    assert.ok(!skipped.reason.includes("short_circuit"))
  }
})

test("every example and result tab has a distinct, reloadable Playground URL", () => {
  const domains = ["risk", "fraud", "security", "agent-governance"].map(id => {
    const { groups } = JSON.parse(readFileSync("../examples/test/" + id + "/cases.json", "utf8"))
    return { id, groups: groups.map(g => ({ ...g, containers: g.containers ?? [] })) }
  })
  const catalog = { domains }
  const seen = new Set()
  for (const domain of domains) for (const scenario of domain.groups) for (const example of scenario.examples) {
    for (const tab of tabOrder) {
      const hash = "#/playground/" + [domain.id, scenario.pipeline, example.id, tab].join("/")
      const route = readRoute(hash, catalog)
      assert.equal(route.selected.example, example)
      assert.equal(route.resultTab, tab)
      const canonical = routeHash(route)
      assert.ok(!seen.has(canonical), canonical)
      seen.add(canonical)
      assert.equal(routeHash(readRoute(canonical, catalog)), canonical)
    }
  }
})

test("links preserve menu and policy navigation without embedding drafts or requiring a saved run", () => {
  const scenario = { pipeline: "check", containers: [], examples: [{ id: "a" }] }
  const extra = { pipeline: "lookup", containers: ["redis"], examples: [{ id: "b" }] }
  const domain = { id: "risk", groups: [scenario, extra] }
  const catalog = { domains: [domain] }
  const start = "#/playground/risk/check/a/"
  for (const hash of [
    start + "trace?filters=1&scope=check&condition=hit",
    start + "resources?kind=lookup", start + "request?view=history",
    start + "raw?view=code&runtime=typescript", start + "compare?view=what-if&field=12",
    "#/resources/risk/provider.redis?driver=redis",
    "#/resources/risk/provider.redis?policy=provider.redis&context=risk%2Flookup%2Fb&file=resources.yaml&at=10-15",
  ]) assert.equal(routeHash(readRoute(hash, catalog)), hash)
  const project = { ...catalog, origin: "examples" }
  assert.equal(readRoute(start + "overview?mode=docker", project).mode, "local")
  const legacy = readRoute(start + "overview?mode=docker", { ...project, capabilities: { simulator: true } })
  assert.equal(legacy.mode, "local")
  assert.equal(routeHash(legacy), start + "overview")
  assert.equal(readRoute("#/playground/risk/lookup/b/raw?mode=local", catalog).mode, "docker")
  assert.equal(routeHash(readRoute(start + "bad?run=gone&view=invalid&source=secret", catalog)), start + "overview")
  assert.equal(routeHash(readRoute("#/playground/%zz", catalog)), start + "overview")
  const run = { id: "recent", ...readRoute(start, catalog).selected, mode: "local", source: "private" }
  const route = readRoute(start + "request?run=recent", catalog, undefined, [run])
  assert.equal(routeHash({ ...route, preview: { symbol: "pipeline.check", run } }),
    start + "request?run=recent&policy=pipeline.check&sourceRun=recent")
})
