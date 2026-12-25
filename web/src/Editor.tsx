import { useLayoutEffect, useRef } from "react"
import { EditorView, lineNumbers, keymap } from "@codemirror/view"
import { EditorState, Compartment } from "@codemirror/state"
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands"
import { json } from "@codemirror/lang-json"
import { foldAll, unfoldAll, foldGutter, bracketMatching, syntaxHighlighting, HighlightStyle } from "@codemirror/language"
import { tags } from "@lezer/highlight"

const colors = HighlightStyle.define([
  { tag: tags.propertyName, color: "var(--cc-code-name)" },
  { tag: tags.string, color: "var(--cc-code-string)" },
  { tag: [tags.number, tags.bool, tags.null], color: "var(--cc-code-number)" },
  { tag: tags.invalid, textDecoration: "underline wavy var(--cc-danger)" },
])

export default function Editor({ source, onChange, onRun, label, busy }: {
  source: string; onChange: (source: string) => void; onRun?: () => void; label: string; busy: boolean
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
        config.of([]), json(), lineNumbers(), history(), bracketMatching(),
        syntaxHighlighting(colors), EditorView.lineWrapping,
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
  }, [config, onChange])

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

export function ResponseViewer({ source, fold, expand }: { source: string; fold: string; expand: string }) {
  const host = useRef<HTMLDivElement>(null)
  const view = useRef<EditorView>(null)
  useLayoutEffect(() => {
    const editor = new EditorView({
      parent: host.current!,
      doc: source,
      extensions: [
        json(), foldGutter(), lineNumbers(), syntaxHighlighting(colors), EditorView.lineWrapping,
        EditorState.readOnly.of(true), EditorView.editable.of(false),
        EditorView.contentAttributes.of({ tabindex: "0" }),
      ],
    })
    view.current = editor
    return () => editor.destroy()
  }, [source])
  return <>
    <div className="tools">
      <button onClick={() => foldAll(view.current!)}>{fold}</button>
      <button onClick={() => unfoldAll(view.current!)}>{expand}</button>
    </div>
    <div ref={host} className="editor response-view"/>
  </>
}
