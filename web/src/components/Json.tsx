import { memo, type ReactNode } from "react"
import { highlightTree, tagHighlighter, tags } from "@lezer/highlight"
import { parser } from "@lezer/json"

export const jsonColors = tagHighlighter([
  { tag: tags.propertyName, class: "json-key" },
  { tag: tags.string, class: "json-string" },
  { tag: [tags.number, tags.bool, tags.null], class: "json-literal" },
  { tag: tags.invalid, class: "json-invalid" },
])

// Render original token slices, including large integers and escaped strings.
export const JsonTokens = memo(function JsonTokens({ source }: { source: string }) {
  const parts: ReactNode[] = []
  let offset = 0
  highlightTree(parser.parse(source), jsonColors, (from, to, style) => {
    parts.push(source.slice(offset, from), <span key={from} className={style}>{source.slice(from, to)}</span>)
    offset = to
  })
  return <>{parts}{source.slice(offset)}</>
})

export const JsonSnippet = memo(function JsonSnippet({ source }: { source: string }) {
  const lines = source.split("\n").map((_, i) => i + 1).join("\n")
  return <pre className="json-snippet" data-lines={lines}><code><JsonTokens source={source}/></code></pre>
})
