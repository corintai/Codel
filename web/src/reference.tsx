import { contractsView } from "./resourceFiles"
import { ArrowUpRight } from "lucide-react"
import type { ReactNode } from "react"

const pages: Record<string, string> = {
  "registry.yaml": "registry", "input-schema.yaml": "context",
  "resources.yaml": "contracts", [contractsView]: "contracts",
  pipelines: "pipeline", rules: "rule", rulesets: "ruleset",
  tables: "table", features: "feature", states: "state", actions: "action",
}
export function referenceTopic(file: string) {
  return pages[file.split("/")[0]] ?? "overall"
}

export function Reference({ topic, children }: { topic: string; children: ReactNode }) {
  return <a className="reference-link" target="_blank" rel="noopener noreferrer"
    href={`https://github.com/corintai/Codel/blob/main/spec/0.1/${topic}.md`}>
    {children}<ArrowUpRight size={13}/>
  </a>
}
