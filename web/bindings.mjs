// Construct a read-only index from the example bindings. Never forward connection
// settings, credentials, payload templates, headers or environment values.
import { readFileSync } from "node:fs"
import { parse, stringify } from "yaml"

const { source, catalog } = JSON.parse(readFileSync(0, "utf8"))
const bindings = parse(source)
const sections = ["feature_sources", "services", "lists", "models", "state_stores", "graphs"]
const provider = bindings.provider.map(p => {
  const entry = { id: p.id, type: p.type, driver: p.driver }
  for (const section of sections) {
    if (!p[section]) continue
    entry[section] = Object.fromEntries(Object.entries(p[section]).map(([id, asset]) => {
      const meta = {}
      if (section === "feature_sources" && p.driver === "sqlite") meta.table = asset.table ?? id
      if (section === "services") meta.operations = Object.keys(asset.operations)
      return [id, meta]
    }))
  }
  return entry
})
const destinations = Object.fromEntries(Object.entries(bindings.destinations ?? {})
  .map(([id, item]) => [id, { providers: item.providers }]))
process.stdout.write(JSON.stringify({
  "bindings.yaml": stringify({ provider, destinations }),
  "catalog.yaml": stringify(catalog),
}))
