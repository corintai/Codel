// Only the embedded CLI server marks its index. The integration server keeps
// its existing endpoints, Docker sessions and data sources.
export const offline = typeof document !== "undefined" && !!document.querySelector('meta[name="codel-offline"]')
let token = ""
let snapshot = ""
if (offline) {
  token = new URLSearchParams(location.hash.slice(1)).get("token") ?? ""
  if (token) history.replaceState(null, "", location.pathname)
  try {
    if (token) sessionStorage.setItem("codel-session", token)
    else token = sessionStorage.getItem("codel-session") ?? ""
  } catch { /* A fresh launch link still works with storage blocked. */ }
}

export async function api(path: string, options: RequestInit = {}) {
  if (!offline) return fetch(path, options)
  const headers = new Headers(options.headers)
  headers.set("Authorization", "Bearer " + token)
  if (snapshot) headers.set("X-Codel-Snapshot", snapshot)
  const route = path.replace("/api/catalog", "/api/project").replace("/api/policy/", "/api/sets/")
    .replace("/api/preview", "/api/run").replace("/api/", "/api/v1/")
  const response = await fetch(route, { ...options, headers, redirect: "error" })
  if (response.ok && (route === "/api/v1/project" || route === "/api/v1/reload")) {
    const data = await response.json()
    snapshot = data.snapshot
    for (const domain of data.domains) {
      for (const group of domain.groups) {
        group.translations = domain.translations
        for (const example of group.examples) example.translations = domain.translations
      }
    }
    return Response.json(data)
  }
  if (response.ok && route.startsWith("/api/v1/sets/")) {
    const { files, catalog } = await response.json()
    if (catalog && !Object.hasOwn(files, "catalog.yaml")) files["catalog.yaml"] = JSON.stringify(catalog, null, 2)
    return Response.json(files)
  }
  return response
}

export function post(path: string, body: object) {
  return api("/api/" + path, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) })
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
