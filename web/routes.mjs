// Derive Kafka destinations from the checked-in examples only. Fail closed if
// a delivery provider could leave the simulator's private fixtures.
import { readFileSync } from "node:fs"
import { parse } from "yaml"

const { bindings, files } = JSON.parse(readFileSync(0, "utf8"))
const { provider, destinations = {} } = parse(bindings)
const kafka = {}
const http = new Set(["CORINT_SCENARIO_CHECKS", "CODEL_TRANSFER_AUDIT", "CODEL_AGENT_WEBHOOK", "CODEL_AGENT_SMS"])
for (const [name, destination] of Object.entries(destinations)) {
  for (const id of destination.providers) {
    const p = provider.find(p => p.id === id)
    if (p.type === "http" && [...http].some(key => p.url === "${" + key + "}")) continue
    if (p.type !== "mq" || p.driver !== "kafka" || p.brokers.length !== 1 ||
        !["${CODEL_AGENT_KAFKA}", "${CODEL_TRANSFER_KAFKA}"].includes(p.brokers[0]) ||
        !/^[a-z][a-z0-9._-]+$/.test(p.topic) || kafka[name]) throw Error("Unsupported delivery provider " + id)
    kafka[name] = { provider: id, topic: p.topic, fields: p.fields }
  }
}
const routes = {}
if (Object.keys(kafka).length) {
  for (const content of Object.values(files)) {
    const pipeline = parse(content)?.pipeline
    for (const row of pipeline?.decision ?? []) {
      for (const { action, to } of row.results?.actions ?? []) {
        if (kafka[to]) (routes[pipeline.id] ??= {})[action] = kafka[to]
      }
    }
  }
}
process.stdout.write(JSON.stringify(routes))
