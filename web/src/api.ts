import { contractsView } from "./resourceFiles"
import { stringify } from "yaml"
import { formatJson } from "./request"

// Every view uses the same authenticated, snapshot-scoped Rust API.
// The server advertises synthetic providers only for its own bundled examples.
export let offline = true
let token = ""
let snapshot = ""
if (typeof location !== 'undefined') {
  token = new URLSearchParams(location.hash.slice(1)).get("token") ?? ""
  if (token) history.replaceState(null, "", location.pathname + location.search)
  try {
    if (token) sessionStorage.setItem("codel-session", token)
    else token = sessionStorage.getItem("codel-session") ?? ""
  } catch { /* A fresh launch link still works with storage blocked. */ }
}

export async function api(path: string, options: RequestInit = {}) {
  if (!path.startsWith("/api/v1/")) throw Error("Invalid API route")
  const headers = new Headers(options.headers)
  headers.set("Authorization", "Bearer " + token)
  if (snapshot) headers.set("X-Codel-Snapshot", snapshot)
  const route = path
  const response = await fetch(route, { ...options, headers, redirect: "error" })
  if (response.ok && (route === "/api/v1/project" || route === "/api/v1/reload")) {
    const data = await response.json()
    snapshot = data.snapshot
    offline = !data.capabilities?.simulator
    for (const domain of data.domains) {
      for (const group of domain.groups) {
        group.translations = domain.translations
        for (const example of group.examples) {
          example.translations = domain.translations
          // Raw requests retain the indentation of their enclosing suite.
          // Normalize once, before the editor, reset and scenario checks share them.
          if (example.source) example.source = formatJson(example.source)
        }
      }
    }
    return Response.json(data)
  }
  if (response.ok && route.startsWith("/api/v1/sets/")) {
    const { files, catalog } = await response.json()
    // Offline exports only carry frozen contracts. Preserve any actual source verbatim.
    if (catalog && !Object.hasOwn(files, "resources.yaml")) {
      files[contractsView] = stringify(catalog)
    }
    return Response.json(files)
  }
  return response
}

export function post(path: string, body: object) {
  return api("/api/v1/" + path, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) })
}

export async function downloadOffline(runId: string, kind: string) {
  const response = await post("export", { runId, kind })
  if (!response.ok) throw Error((await response.json()).error || String(response.status))
  const link = document.createElement("a")
  const replayOnly = response.headers.get("x-codel-replay-only") === "true"
  link.download = "codel-" + (replayOnly ? "replay" : kind) + (kind === "patch" ? ".json" : ".zip")
  link.href = URL.createObjectURL(await response.blob())
  link.click()
  setTimeout(() => URL.revokeObjectURL(link.href), 1000)
  return replayOnly
}
