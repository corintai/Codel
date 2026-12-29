import { useState } from "react"
import { diffLines } from "diff"
import Editor from "./Editor"
import { DesignButton } from "./components/design"
import { useLabels } from "./model"

export type PolicyEditProps = {
  original: string
  file: string
  source: string
  busy: boolean
  run?: (text: string) => void
  cancel: () => void
}

export function PolicyEdit({ file, original, source, busy, cancel, run }: PolicyEditProps) {
  const { t } = useLabels()
  const [text, change] = useState(source)
  const [diff, compare] = useState(false)
  function download() {
    const a = document.createElement("a")
    a.href = URL.createObjectURL(new Blob([text], { type: "application/yaml" }))
    a.download = file.split("/").at(-1)!
    a.click()
    setTimeout(() => URL.revokeObjectURL(a.href), 1000)
  }
  const parts = diff && diffLines(original, text, { maxEditLength: 1000 })
  return <>
    <div className="source-status policy-edit-tools">
      <span>{t("Temporary copy", "临时副本")}</span>
      <DesignButton onClick={() => compare(!diff)}>{diff ? t("Edit", "编辑") : t("Diff", "对比")}</DesignButton>
      <DesignButton onClick={() => change(original)} disabled={text === original}>{t("Reset", "重置")}</DesignButton>
      <DesignButton onClick={download}>{t("Download YAML", "下载 YAML")}</DesignButton>
      <DesignButton onClick={cancel}>{t("Cancel", "取消")}</DesignButton>
      <DesignButton variant="primary" disabled={!run || busy || !text.trim()} onClick={() => run?.(text)}>
        {t("Run with changes", "试运行")}
      </DesignButton>
    </div>
    {diff ? <pre className="policy-diff">{parts ? parts.map((part, i) =>
      <span key={i} className={part.added ? "added" : part.removed ? "removed" : ""}>{part.value}</span>)
      : t("Too many changes to display.", "改动过多，无法展示。")}</pre>
    : <Editor policy busy={busy} source={text} label={file} onChange={change} onRun={() => text.trim() && run?.(text)}/>}
  </>
}
