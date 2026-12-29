import { yaml } from "@codemirror/lang-yaml"
import { DesignButton } from "./components/design"
import { useLayoutEffect, useRef, type ReactNode } from "react"
import { EditorView, lineNumbers, keymap } from "@codemirror/view"
import { EditorState, Compartment } from "@codemirror/state"
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands"
import { json } from "@codemirror/lang-json"
import {
  foldAll, unfoldAll, foldGutter, foldKeymap, foldService, foldInside,
  syntaxTree, bracketMatching, syntaxHighlighting,
} from "@codemirror/language"
import { jsonColors } from "./components/Json"

// CodeMirror's default fold ranges must cross a line break. Also accept a
// complete object or array on one line, without reformatting the input.
const inlineFold = foldService.of((state, from, to) => {
  let range: { from: number; to: number } | null = null
  syntaxTree(state).iterate({ from, to, enter(node) {
    if (range) return false
    if (node.from < from || node.to > to || (node.name !== "Object" && node.name !== "Array")) return
    if (!node.node.lastChild?.type.isError) range = foldInside(node.node)
    return false
  } })
  return range
})

const jsonView = [
  json(), inlineFold, foldGutter(), lineNumbers(), syntaxHighlighting(jsonColors), bracketMatching(), keymap.of(foldKeymap),
]

export default function Editor({ source, onChange, onRun, label, busy, policy }: {
  source: string; onChange: (source: string) => void; onRun?: () => void; policy?: boolean; label: string; busy: boolean
}) {
  const host = useRef<HTMLDivElement>(null)
  const initial = useRef(source)
  const view = useRef<EditorView>(null)
  const runRef = useRef(onRun)
  runRef.current = onRun
  const config = useRef(new Compartment()).current

  useLayoutEffect(() => {
    const editor = new EditorView({
      parent: host.current!,
      doc: initial.current,
      extensions: [
        config.of([]), policy ? [yaml(), foldGutter(), lineNumbers(), keymap.of(foldKeymap), bracketMatching(), syntaxHighlighting(jsonColors)] : jsonView, history(), EditorView.lineWrapping,
        keymap.of([
          { key: "Mod-Enter", run: () => { runRef.current?.(); return true } },
          { key: "Escape", run: current => { current.contentDOM.blur(); return true } },
          ...historyKeymap, ...defaultKeymap, indentWithTab,
        ]),
        EditorView.updateListener.of(update => {
          if (update.docChanged) onChange(update.state.doc.toString())
        }),
      ],
    })
    view.current = editor
    return () => editor.destroy()
  }, [config, onChange, policy])

  useLayoutEffect(() => {
    const editor = view.current!
    const changed = source !== editor.state.doc.toString()
    editor.dispatch({
      changes: changed ? { from: 0, to: editor.state.doc.length, insert: source } : undefined,
      effects: config.reconfigure([
        EditorState.readOnly.of(busy), EditorView.editable.of(!busy),
        EditorView.contentAttributes.of({ "aria-label": label, spellcheck: "false" }),
      ]),
    })
  }, [source, config, label, busy])
  return <div className="editor" ref={host} />
}

export function ResponseViewer({ source, fold, expand, label, children, compact }: {
  source: string; fold: string; expand: string; label: string; children?: ReactNode; compact?: boolean
}) {
  const host = useRef<HTMLDivElement>(null)
  const view = useRef<EditorView>(null)
  useLayoutEffect(() => {
    const editor = new EditorView({
      parent: host.current!,
      doc: source,
      extensions: [
        jsonView,
        EditorState.readOnly.of(true), EditorView.editable.of(false),
        EditorView.contentAttributes.of({ "aria-label": label, tabindex: "0" }),
      ],
    })
    view.current = editor
    return () => editor.destroy()
  }, [source, label])
  return <div className={compact ? "raw-response compact" : "raw-response"} role="group" aria-label={label}>
    <div className="tools">
      <DesignButton variant="ghost" onClick={() => unfoldAll(view.current!)}>{expand}</DesignButton>
      <DesignButton variant="ghost" onClick={() => foldAll(view.current!)}>{fold}</DesignButton>
      {children}
    </div>
    <div ref={host} className="editor response-view"/>
  </div>
}
