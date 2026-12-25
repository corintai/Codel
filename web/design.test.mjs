import assert from "node:assert/strict"
import { readFileSync, readdirSync } from "node:fs"
import test from "node:test"
import { createElement as h } from "react"
import { renderToStaticMarkup } from "react-dom/server"
import { createServer } from "vite"
import { formatDateTime } from "./src/utils/dateTimeFormat.ts"

test("shared controls expose local labels, status and keyboard semantics", async t => {
  const vite = await createServer({
    server: { middlewareMode: true, hmr: false, watch: null }, appType: "custom", optimizeDeps: { noDiscovery: true },
  })
  t.after(() => vite.close())
  const { DesignAlert, DesignBadge, DesignButton, DesignTabs } = await vite.ssrLoadModule("/src/components/design.tsx")
  const { Language } = await vite.ssrLoadModule("/src/model.ts")
  const render = (component, props, lang = "en-US") =>
    renderToStaticMarkup(h(Language.Provider, { value: lang }, h(component, props)))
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
  const tabs = render(DesignTabs, { id: "result", tabs: [["A"], ["B"]], value: 1, label: "Details" })
  assert.equal(tabs.match(/tabindex="0"/gi).length, 1)
  assert.match(tabs, /aria-selected="true"[^>]*>B/)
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
