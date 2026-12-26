import { jsonLanguage } from "@codemirror/lang-json"

export type Parameter = { path: string; from: number; to: number; raw: string; type: "number" | "boolean" | "string" }

// Use token offsets so editing one field never rounds another numeric literal.
export function parameters(source: string) {
  const fields: Parameter[] = []
  const tree = jsonLanguage.parser.parse(source)
  function walk(node: typeof tree.topNode, path: string) {
    const { name, from, to } = node
    if (name === "Property") {
      const key = node.firstChild!
      walk(node.lastChild!, path + "." + JSON.parse(source.slice(key.from, key.to)))
    } else if (["Number", "String", "True", "False"].includes(name)) {
      const raw = source.slice(from, to)
      fields.push({ path, from, to, raw, type: name === "Number" ? "number" : name === "String" ? "string" : "boolean" })
    } else {
      let i = 0
      for (let n = node.firstChild; n; n = n.nextSibling) {
        if (n.type.isError || ["[", "]", "{", "}", ","].includes(n.name)) continue
        walk(n, name === "Array" ? path + "[" + i++ + "]" : path)
      }
    }
  }
  walk(tree.topNode, "facts")
  return fields
}

export function variant(source: string, fields: Parameter[], edits: Record<number, string>) {
  let out = "", last = 0
  for (const f of fields) {
    if (!Object.hasOwn(edits, f.from)) continue
    const value = edits[f.from]
    if (f.type === "number" && (!/^-?(0|[1-9]\d*)(\.\d+)?([eE][+-]?\d+)?$/.test(value) || !Number.isFinite(Number(value)))) return
    out += source.slice(last, f.from) + (f.type === "string" ? JSON.stringify(value) : value)
    last = f.to
  }
  return out + source.slice(last)
}
