import { lazy, memo, Suspense, useEffect, useMemo, useState } from "react"
import { Check, ChevronDown, ChevronRight, Copy } from "lucide-react"
import { DesignButton, DesignIconButton } from "./design"
import { JsonSnippet, JsonTokens } from "./Json"
import { formatJson } from "../request"
import { useLabels } from "../model"

const ResponseViewer = lazy(() => import("../Editor").then(m => ({ default: m.ResponseViewer })))

export function JsonValue({ value }: { value: unknown }) {
  if (value === undefined) return <>—</>
  if (value === null || typeof value !== "object")
    return <span className={typeof value === "string" ? "json-string" : "json-literal"}>{JSON.stringify(value)}</span>
  return <InlineCollection source={formatJson(JSON.stringify(value), true)}/>
}

function InlineCollection({ source }: { source: string }) {
  const { t } = useLabels()
  const [open, setOpen] = useState(true)
  if (source.length === 2) return <>{source}</>
  return <span className="json-inline">
    <button type="button" aria-expanded={open} onClick={() => setOpen(!open)}
      aria-label={open ? t("Collapse JSON", "折叠 JSON") : t("Expand JSON", "展开 JSON")}>
      {open ? <ChevronDown size={14}/> : <ChevronRight size={14}/>}
    </button>
    {open ? <JsonTokens source={source}/> : source[0] + "…" + source.at(-1)}
  </span>
}

export function CopyJson({ read, label, iconOnly = false, disabled }: {
  read: () => string; label: string; iconOnly?: boolean; disabled?: boolean
}) {
  const { t } = useLabels()
  const [copied, setCopied] = useState<boolean>()
  async function copy() {
    try { await navigator.clipboard.writeText(read()); setCopied(true) }
    catch { setCopied(false) }
  }
  useEffect(() => {
    if (copied === undefined) return
    const timer = setTimeout(() => setCopied(undefined), 1800)
    return () => clearTimeout(timer)
  }, [copied])
  const status = copied ? t("Copied", "已复制") : copied === false ? t("Copy failed", "复制失败") : ""
  const icon = copied ? <Check/> : <Copy/>
  if (iconOnly) return <>
    {status && <small role={copied ? "status" : "alert"}>{status}</small>}
    <DesignIconButton label={label} onClick={copy} disabled={disabled}>{icon}</DesignIconButton>
  </>
  return <DesignButton variant="ghost" onClick={copy} aria-label={label}>
    {icon}<span aria-live="polite">{status || t("Copy", "复制")}</span>
  </DesignButton>
}

export const JsonBlock = memo(function JsonBlock({ source: raw, label, copyLabel, compact }: {
  source: string; label: string; copyLabel?: string; compact?: boolean
}) {
  const { t } = useLabels()
  const source = useMemo(() => formatJson(raw), [raw])
  return <Suspense fallback={<JsonSnippet source={source}/>}>
    <ResponseViewer source={source} label={label} compact={compact}
      fold={t("Collapse all", "全部折叠")} expand={t("Expand all", "全部展开")}>
      <CopyJson read={() => source} label={copyLabel ?? t("Copy", "复制") + " · " + label}/>
    </ResponseViewer>
  </Suspense>
})
