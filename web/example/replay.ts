import { readFileSync } from "node:fs"
import codel from "@corint/codel"

const record = readFileSync("record.json", "utf8")
const catalog = JSON.parse(readFileSync("scenario.json", "utf8")).resource_contracts
const policy = new codel.Policy("policy")
try {
  console.log(JSON.stringify(policy.replay(record, catalog)))
} finally {
  policy.close()
}
