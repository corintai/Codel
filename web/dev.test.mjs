import assert from "node:assert/strict"
import { spawn } from "node:child_process"
import { once } from "node:events"
import { createInterface } from "node:readline"
import test from "node:test"

test("dev serves Vite and forwards authenticated runs to this checkout's CLI", async t => {
  const child = spawn(process.execPath, ["scripts/dev.mjs", "--no-open"], {
    stdio: ["ignore", "pipe", "inherit"],
  })
  const done = once(child, "close")
  t.after(async () => {
    child.kill()
    await done
  })
  const output = createInterface({ input: child.stdout })
  let url
  for await (const line of output) {
    if (line.startsWith("http://127.0.0.1:")) {
      url = new URL(line)
      break
    }
  }
  assert.ok(url, "missing development URL")
  const headers = { authorization: "Bearer " + new URLSearchParams(url.hash.slice(1)).get("token") }
  const html = await (await fetch(url)).text()
  assert.match(html, /@vite\/client/)
  assert.match(html, /@react-refresh/)
  const icon = html.match(/rel="icon" href="([^"]+)"/)[1]
  assert.equal((await fetch(new URL(icon, url))).headers.get("content-type"), "image/png")
  const project = new URL("/api/v1/project", url)
  assert.equal((await fetch(project)).ok, false)
  const response = await fetch(project, { headers })
  assert.ok(response.ok)
  const { snapshot, domains, capabilities } = await response.json()
  assert.equal(capabilities.simulator, true)
  const domain = domains[0]
  const group = domain.groups.find(g => !g.containers.length)
  const example = group.examples[0]
  const run = origin => fetch(new URL("/api/v1/run", url), {
    method: "POST",
    headers: { ...headers, origin, "x-codel-snapshot": snapshot, "content-type": "application/json" },
    body: JSON.stringify({ domain: domain.id, pipeline: group.pipeline, case: example.id, source: example.source }),
  })
  assert.equal((await run("https://example.org")).ok, false)
  const result = await (await run(url.origin)).json()
  assert.equal(result.evidence, "live")
  assert.equal(result.checks.at(-1).passed, true)
})
