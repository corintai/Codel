// Release-only smoke test. The browser driver is never packaged in the CLI.
const { chromium } = require("playwright")
const assert = require("node:assert/strict")
const { spawn, execFileSync } = require("node:child_process")
const { mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } = require("node:fs")
const { tmpdir } = require("node:os")
const { join, resolve } = require("node:path")
const { createInterface } = require("node:readline")
const { once } = require("node:events")

const cli = resolve(process.argv[2])
async function visit(browser, cwd, check, status = "Matches expected result") {
  const child = spawn(cli, ["playground", "--no-open", "--port", "0"], {
    cwd, env: { ...process.env, PATH: "" }, stdio: ["ignore", "pipe", "inherit"],
  })
  const closed = once(child, "exit")
  const page = await browser.newPage({ locale: "en-US" })
  const errors = []
  page.on("pageerror", e => errors.push(e.message))
  page.on("response", r => { if (!r.ok()) errors.push(r.status() + " " + r.url()) })
  try {
    const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]()
    await lines.next()
    const url = (await lines.next()).value
    assert.ok(url.startsWith("http://127.0.0.1:"))
    await page.goto(url)
    await page.getByText(status, { exact: true }).last().waitFor()
    assert.ok(!page.url().includes("token="))
    await check(page)
    assert.deepEqual(errors, [])
  } finally {
    await page.close()
    child.kill("SIGINT")
    await closed
  }
}

async function checkHeader(page) {
  const header = page.locator("header")
  assert.deepEqual(await header.getByRole("combobox").evaluateAll(nodes => nodes.map(n => n.getAttribute("aria-label"))),
    ["Theme", "Language"])
  assert.equal(await page.getByRole("button", { name: "Reload project" }).count(), 0)
  assert.equal(await header.getByText(/Built-in examples/).count(), 0)
  assert.equal(await page.getByRole("button", { name: "Policy", exact: true }).count(), 0)
  await page.getByRole("button", { name: "Scenario guide" }).waitFor()
}

async function main() {
  const root = mkdtempSync(join(tmpdir(), "codel-browser-"))
  const browser = await chromium.launch({ channel: process.env.CODEL_TEST_BROWSER })
  try {
    await visit(browser, root, async page => {
      const button = name => page.getByRole("button", { name, exact: true })
      await page.getByText("118 cases").waitFor()
      await checkHeader(page)
      await page.getByRole("button", { name: /^Run locally/ }).waitFor()
      const editor = page.getByRole("textbox", { name: "JSON request" })
      const initial = await editor.innerText()
      assert.equal(initial, JSON.stringify(JSON.parse(initial), null, 2))
      await button("Format").click()
      assert.equal(await button("Reset").isEnabled(), false)
      await page.getByRole("tab", { name: "Request", exact: true }).click()
      const block = name => page.getByRole("group", { name, exact: true }).locator(".cm-line").allTextContents()
      await page.getByRole("group", { name: "Request JSON", exact: true }).locator(".cm-line").first().waitFor()
      assert.equal((await block("Request JSON")).join("\n"), initial)
      assert.ok(!Object.hasOwn(JSON.parse((await block("Original case expectations")).join("\n")), "source"))
      await button("Run history").click()
      await button("Replay").click()
      await page.getByText("Matches the saved decision").waitFor()
      await button("Replay case").click()
      await page.getByText(/Recorded case ·/).waitFor()
      const download = page.getByRole("button", { name: "Download run" })
      const prompt = page.waitForEvent("dialog")
      const started = download.click()
      const dialog = await prompt
      assert.equal(dialog.type(), "confirm")
      assert.match(dialog.message(), /sensitive data/)
      const saved = page.waitForEvent("download")
      await dialog.accept()
      await started
      const file = await saved
      assert.match(file.suggestedFilename(), /^codel-.*\.json$/)
      const run = JSON.parse(readFileSync(await file.path(), "utf8"))
      assert.equal(run.case, "low-debt-burden")
      assert.equal(run.record.result.Ok.outcome, "APPROVE")
      assert.equal(run.record.facts.income, 10000)
      assert.ok(run.response.execution_id)
      await page.getByRole("tab", { name: "Trace" }).click()
      await page.getByRole("button", { name: "What-if" }).click()
      const preview = page.getByRole("dialog")
      await preview.getByRole("combobox", { name: "Input field" }).click()
      await page.getByRole("option", { name: "facts.installment" }).click()
      await preview.getByRole("spinbutton", { name: "facts.installment" }).fill("4000")
      await preview.getByTitle("DECLINE", { exact: true }).first().waitFor()
      // A preview has no saved run ID. Export its edited input, never the parent replay.
      await preview.getByRole("button", { name: "Export test case" }).click()
      const zip = page.waitForEvent("download")
      await button("Download ZIP").click()
      const facts = execFileSync("unzip", ["-p", await (await zip).path(), "request.json"], { encoding: "utf8" })
      assert.equal(JSON.parse(facts).installment, 4000)
    })
    const exported = join(root, "exported")
    execFileSync(cli, ["playground", "--export-examples", exported], { cwd: root })
    for (const [cwd, file, expected, absent] of [
      [root, "resources.yaml", "provider", "cases.json#resource_contracts"],
      [exported, "cases.json#resource_contracts", "schema_version", "resources.yaml"],
    ]) {
      await visit(browser, cwd, async page => {
        await page.getByRole("button", { name: /^View policy ·/ }).click()
        const dialog = page.getByRole("dialog")
        await dialog.getByRole("button", { name: file, exact: true }).click()
        await dialog.getByLabel("YAML source").getByText(expected, { exact: true }).first().waitFor()
        assert.equal(await dialog.getByRole("button", { name: absent, exact: true }).count(), 0)
        assert.equal(await dialog.getByRole("button", { name: "Edit", exact: true }).count(), 0)
        if (cwd === exported) await dialog.getByText("Public contracts · Read only").waitFor()
      })
    }
    // PATH is empty for the server. Exercise every local live scenario through
    // the same controls as a user, including the per-case preview endpoint.
    await visit(browser, root, async page => {
      const button = name => page.getByRole("button", { name, exact: true })
      await page.getByText("118 cases").waitFor()
      await checkHeader(page)
      const requests = []
      page.on("request", req => {
        if (req.url().endsWith("/api/v1/run") && req.postDataJSON().verify) requests.push(req.postDataJSON().source)
      })
      let total = 0, recorded = 0
      for (const domain of await page.locator("button.domain").all()) {
        if (await domain.getAttribute("aria-expanded") !== "true") await domain.click()
        for (const row of await page.locator(".scenario-row > button:first-child").all()) {
          const count = Number(await row.locator("small").innerText())
          await row.click()
          const docker = await row.locator(".docker-required").count() > 0
          await page.getByRole("button", { name: docker ? /^(Run with Docker|Upgrade to run)/ : /^Run locally/ }).waitFor()
          assert.ok(!page.url().includes("mode="))
          if (docker) {
            const runDocker = page.getByRole("button", { name: /^Run with Docker/ })
            const upgrade = page.getByRole("button", { name: /^Upgrade to run/ })
            if (await upgrade.count()) {
              await page.getByText(/Live simulation requires Codel Full/).waitFor()
              await upgrade.click()
              const confirmation = page.getByRole("alertdialog")
              await confirmation.waitFor()
              await confirmation.getByRole("button", { name: "Upgrade and run" }).waitFor()
              await confirmation.getByText(/GitHub Releases/).waitFor()
              await button("Cancel").click()
            } else if (!recorded) {
              assert.equal(await button("End session").count(), 0)
              const setup = page.locator(".setup-notice")
              await setup.getByText(/Install .*Docker CLI/).waitFor()
              if (process.platform === "darwin") {
                assert.match(await setup.locator("code").innerText(), /^brew install (colima )?docker$/)
              }
              await button("Check again").click()
              const request = page.waitForRequest(req => req.url().endsWith("/api/v1/run"))
              await runDocker.click()
              assert.equal((await request).postDataJSON().mode, "docker")
              await page.locator(".failure").getByText(/Install .*Docker CLI/).waitFor()
              await page.locator(".service").getByText(/Docker unavailable/).waitFor()
            }
            await button("Replay case").click()
            await page.getByText(/Recorded case ·/).waitFor()
            await page.getByText("Matches expected result", { exact: true }).waitFor()
          }
          await button(docker ? "Replay all" : "Check all").click()
          const dialog = page.getByRole("dialog")
          const status = dialog.getByRole("status")
          await status.filter({ hasText: count + " / " + count + " ·" }).waitFor()
          assert.equal(await status.innerText(), count + " / " + count + " · " + count + " passed · No action delivery", await row.innerText())
          if (docker) recorded += count
          else total += count
          await button("Close").click()
          await dialog.waitFor({ state: "hidden" })
        }
      }
      assert.equal(requests.length, 118)
      for (const source of requests) {
        assert.match(source, /^\{\n  "/)
        assert.ok(source.endsWith("\n}"))
      }
      assert.equal(total, 80)
      assert.equal(recorded, 38)
      console.log("Browser checked 80 local simulations and 38 Docker-free replays without external tools")
    })
    execFileSync(cli, ["init", "-p", "demo"], { cwd: root })
    const project = join(root, "demo")
    const registry = join(project, "registry.yaml")
    const original = readFileSync(registry, "utf8")
    await visit(browser, project, async page => {
      await checkHeader(page)
      const click = name => page.getByRole("button", { name, exact: true }).click()
      await page.getByRole("button", { name: /^View policy ·/ }).click()
      const reloaded = page.waitForResponse(r => r.url().endsWith("/api/v1/reload"))
      await Promise.all([page.waitForEvent("load"), click("Reload project")])
      assert.ok((await reloaded).ok())
      await click("Edit")
      await page.getByRole("textbox", { name: "registry.yaml" }).click()
      await page.keyboard.press("ControlOrMeta+a")
      await page.keyboard.insertText(original.replace(">= 100", "> 100"))
      await click("Run with changes")
      await page.getByRole("tab", { name: "Compare" }).click()
      await click("Compare draft with original")
      await page.getByText(/REVIEW → APPROVE/).waitFor()
      assert.equal(readFileSync(registry, "utf8"), original)
    })
    // A user-defined set may share an ID with the demo. It must not inherit
    // the demo's labels, data or expected result.
    const repo = join(root, "repo")
    mkdirSync(join(repo, "config"), { recursive: true })
    mkdirSync(join(repo, "policies"))
    const policy = join(repo, "policies", "risk")
    renameSync(project, policy)
    renameSync(join(policy, "registry.yaml"), join(policy, "registry.cdl"))
    rmSync(join(policy, "request.json"))
    rmSync(join(policy, "expected.json"))
    const tests = join(repo, "test", "risk")
    mkdirSync(tests, { recursive: true })
    writeFileSync(join(tests, "request.json"), '{"amount":99}')
    await visit(browser, repo, async page => {
      await page.getByRole("button", { name: "risk", exact: true }).waitFor()
      assert.equal(await page.getByRole("textbox", { name: "JSON request" }).innerText(), '{\n  "amount": 99\n}')
      await page.getByText("Approved", { exact: true }).first().waitFor()
      await page.getByRole("button", { name: /^View policy ·/ }).click()
      await page.getByRole("button", { name: "registry.cdl", exact: true }).waitFor()
    }, "No expectation")
  } finally {
    await browser.close()
    rmSync(root, { recursive: true, force: true })
  }
}

main().catch(e => { console.error(e); process.exitCode = 1 })
