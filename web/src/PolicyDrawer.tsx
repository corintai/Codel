import { contractsView, isResourceView } from "./resourceFiles"
import { api, offline } from "./api"
import { ReloadProject } from "./Offline"
import { PolicyEdit } from "./PolicyEdit"
import type { Preview } from "./navigation"
import { VerticalResizeDivider, limit } from "./components/VerticalResizeDivider"
import { DesignButton, DesignDialog, DesignIconButton, Loading } from "./components/design"
import { DesignSearchInput } from "./components/DesignInput"
import { formatDateTime } from "./utils/dateTimeFormat"
import { useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react"
import {
  ArrowLeft, ArrowRight, Check, ChevronDown, ChevronRight, Copy, Database, FileCode2,
  Folder, FolderOpen, FoldVertical, Link2, PanelLeft, Play, RefreshCw, UnfoldVertical, X,
} from "lucide-react"
import { Reference, referenceTopic } from "./reference"
import { PolicyContext } from "./links"
import { useLabels, type Domain, type Run, type Scenario } from "./model"
import type { FileInfo, Place, PolicyIndex, Token } from "./policyIndex"
import "./drawer.css"

const key = "codel.source.layout"
function initialSize() {
  const defaults = { width: 0, tree: 242, hidden: false }
  try {
    const saved = JSON.parse(localStorage.getItem(key) || "{}")
    if (Number.isFinite(saved.width) && Number.isFinite(saved.tree) && typeof saved.hidden === "boolean")
      return { width: Number(saved.width), tree: Number(saved.tree), hidden: Boolean(saved.hidden) }
  } catch { /* Private browsing can disable storage. */ }
  return defaults
}

function Directory({ index, current, select }: {
  index: PolicyIndex; current: string; select: (place: Place) => void
}) {
  const { t } = useLabels()
  const [query, search] = useState("")
  const [closed, setClosed] = useState<string[]>([])
  const list = useRef<HTMLElement>(null)
  useLayoutEffect(() => {
    search("")
    setClosed(old => old.filter(folder => !current.startsWith(folder + "/")))
  }, [current])
  useEffect(() => {
    if (!query) list.current?.querySelector("[aria-current]")?.scrollIntoView({ block: "nearest" })
  }, [current, query, closed])
  const groups = new Map<string, string[]>()
  const needle = query.trim().toLowerCase()
  function openFile(path: string) {
    const names = index.files.get(path)!.names
    const match = needle && names.find(name => name.toLowerCase().includes(needle) && index.symbols.get(name)?.file === path)
    select(index.symbols.get(match || "file." + path)!)
    search("")
  }
  for (const [path, file] of index.files) {
    if (![path, ...file.names].some(label => label.toLowerCase().includes(needle))) continue
    const dir = path.slice(0, path.lastIndexOf("/") + 1).replace(/\/$/, "")
    if (!groups.has(dir)) groups.set(dir, [])
    groups.get(dir)!.push(path)
  }
  return <>
    <DesignSearchInput placeholder={t("Find file or symbol…", "搜索文件或名称…")}
        aria-label={t("Search policy files", "搜索策略文件")} value={query} onChange={e => search(e.target.value)}
        onKeyDown={e => { if (e.key === "Enter") list.current?.querySelector<HTMLButtonElement>("button:not(.folder)")?.click() }}/>
    <nav ref={list} aria-label={t("Policy files", "策略文件")}>
      {![...groups].length && <p>{t("No matching files.", "没有匹配的文件。")}</p>}
      {[...groups].sort(([a], [b]) => a.localeCompare(b)).map(([dir, paths]) => {
        const expanded = !closed.includes(dir) || !!query
        return <div key={dir}>
          {dir && <button className="folder" aria-expanded={expanded} disabled={!!query}
            onClick={() => setClosed(expanded ? [...closed, dir] : closed.filter(x => x !== dir))}>
            {expanded ? <><ChevronDown/><FolderOpen/></> : <><ChevronRight/><Folder/></>}
            {dir}<small>{paths.length}</small>
          </button>}
          {expanded && paths.map(path => <button className={dir ? "nested" : ""} title={path} key={path}
            onClick={() => openFile(path)} aria-current={path === current ? "page" : undefined}>
            {isResourceView(path) ? <Database/> : <FileCode2/>}
            <span>{path.split("/").at(-1)}</span>
          </button>)}
        </div>
      })}
    </nav>
  </>
}

type Visit = Place & { scroll?: number }
const lineNumber = (file: FileInfo, at: Place) => file.source.slice(0, at.offset).split("\n").length

function Sample({ table, close }: { table: string; close: () => void }) {
  const { t } = useLabels()
  const [rows, setRows] = useState<Record<string, unknown>[]>()
  const [version, refresh] = useState(0)
  const [failed, setFailed] = useState(false)
  const columns = Object.keys(rows?.[0] ?? {})
  useEffect(() => {
    const controller = new AbortController()
    setFailed(false)
    if (offline) return
    api("/api/v1/samples", { signal: controller.signal }).then(r => { if (!r.ok) throw Error(); return r.json() })
      .then(data => setRows(Array.isArray(data[table]) ? data[table] : [])).catch(() => { if (!controller.signal.aborted) { setRows([]); setFailed(true) } })
    return () => controller.abort()
  }, [table, version])
  return <div className="sample">
    <div><Database size={15}/><b>{table}</b> · {t("Synthetic sample · up to 20 rows", "模拟数据 · 最多 20 行")}
      <DesignIconButton label={t("Refresh rows", "刷新数据")} disabled={!rows}
        onClick={() => { setRows(undefined); refresh(v => v + 1) }}><RefreshCw/></DesignIconButton>
      <DesignIconButton label={t("Close preview", "关闭预览")} onClick={close}><X size={16}/></DesignIconButton>
    </div>
    {failed ? <p role="alert">{t("Could not load sample rows. Refresh to retry.", "模拟数据读取失败，请刷新重试。")}</p>
      : !rows ? <Loading>{t("Loading rows…", "正在加载数据…")}</Loading> : !rows.length ? t("No sample available.", "没有可用的示例。") :
      <table aria-label={table}>
        <thead><tr>{columns.map(c => <th key={c}>{c}</th>)}</tr></thead>
        <tbody>{rows.map((row, i) => <tr key={i}>{columns.map(c =>
          <td key={c}>{String(row[c] ?? "NULL")}
            {c === "occurred_at" && typeof row[c] === "number" &&
              <small>{formatDateTime(row[c] * 1000)}</small>}
          </td>)}</tr>)}</tbody>
      </table>}
  </div>
}

function SourceView({ index, file, current, jump, references, preview, request, folded, toggle }: {
  index: PolicyIndex; file: FileInfo; current: Visit; jump: (where: Place, origin?: Token) => void
  references: (symbol: string) => void; preview: (name: string) => void; request?: unknown
  folded: ReadonlySet<number>; toggle: (line: number) => void
}) {
  const { t } = useLabels()
  const host = useRef<HTMLDivElement>(null)
  const lines = useMemo(() => {
    let start = 0, i = 0
    return file.source.split("\n").map(text => {
      const offset = start
      start += text.length + 1
      const tokens = []
      while (i < file.tokens.length && file.tokens[i].offset < start) tokens.push(file.tokens[i++])
      return { text, offset, tokens }
    })
  }, [file])
  // Wait for the dialog to open and for navigation to reveal any folded ancestors.
  useEffect(() => {
    const frame = requestAnimationFrame(() => {
      const pane = host.current!
      pane.focus({ preventScroll: true })
      const selected = pane.querySelector<HTMLElement>(".located")
      pane.scrollTop = current.scroll ?? Math.max(0, (selected?.offsetTop ?? 0) - pane.clientHeight * 0.3)
    })
    return () => cancelAnimationFrame(frame)
  }, [current, file])

  function render(token: Token) {
    const { offset, end, symbol, target, sample } = token
    const value = file.source.slice(offset, end)
    const link = target
    const destination = link && index.symbols.get(link)
    const uses = symbol && index.refs.get(symbol)
    const title = destination && link.startsWith("row.pipeline.")
      ? t("Go to triggering decision row", "跳转到触发动作的决策行") + " · " + lineNumber(file, destination)
      : destination ? link + " · " + destination.file : symbol
    const cls = token.style + (current.offset === offset && current.end > offset ? " focus" : "")
    const fact = (target || symbol)?.startsWith("facts.") ? (target || symbol)!.split(".").slice(1)
      .reduce<unknown>((obj, k) => obj && typeof obj === "object" && Object.hasOwn(obj, k) ? (obj as Record<string, unknown>)[k] : undefined, request) : undefined
    const info = fact !== undefined ? title + " = " + JSON.stringify(fact) : title
    return <span key={offset} className={cls}>
      {destination ? <button title={info} onClick={() => jump(destination, token)}>{value}</button>
        : sample ? <button title={t("Preview sample rows", "预览模拟数据")} onClick={() => preview(sample)}>{value}</button>
        : <span title={info}>{value}</span>}
      {uses && <button className="usage-count" aria-label={t("Show references", "查看引用") + " · " + symbol + " (" + uses.length + ")"} title={t("Show references", "查看引用") + " · " + symbol}
        onClick={() => references(symbol!)}><Link2 size={11}/>{uses.length}</button>}
    </span>
  }
  let hiddenThrough = 0
  return <div ref={host} className="source-scroll" tabIndex={0} aria-label={t("YAML source", "YAML 源码")}>
    {lines.map(({ text, offset, tokens }, i) => {
      const line = i + 1
      if (line <= hiddenThrough) return null
      const last = file.folds.get(line)
      const collapsed = last !== undefined && folded.has(line)
      if (collapsed) hiddenThrough = last
      const label = !last ? "" : collapsed ? t(`Expand lines ${line}–${last}`, `展开第 ${line}–${last} 行`)
        : t(`Collapse lines ${line}–${last}`, `折叠第 ${line}–${last} 行`)
      let end = offset
      const highlight = current.offset >= offset && current.offset <= offset + text.length
      return <div key={offset} className={"code-line" + (highlight ? " located" : "")}>
        <span className="line-number">{line}
          {last && <button className="fold-toggle" aria-expanded={!collapsed} aria-label={label}
            title={label} onClick={() => toggle(line)}>{collapsed ? <ChevronRight/> : <ChevronDown/>}</button>}
        </span>
        <code className={text.trimStart().startsWith("#") ? "comment" : ""}>
          {tokens.flatMap(token => {
            if (token.end > offset + text.length || token.offset < end) return []
            const before = file.source.slice(end, token.offset)
            end = token.end
            return [before, render(token)]
          })}
          {text.slice(end - offset)}
          {collapsed && <button className="fold-summary" title={label}
            onClick={() => toggle(line)}>… {t(last === line + 1 ? "1 line" : `${last - line} lines`, `${last - line} 行`)}</button>}
        </code>
      </div>
    })}
  </div>
}

export default function PolicyDrawer({ preview, change, domain, failed, refresh, close, choose, run, source, busy, dirty, original, tryDraft }: {
  original?: PolicyIndex; tryDraft?: (file: string, value: string) => void
  preview: Preview; change: (patch: Partial<Preview>) => void
  domain: Domain; failed: boolean; refresh: () => void; close: () => void
  choose: (s: Scenario) => void; run?: Run; source: string; busy: boolean; dirty: boolean
}) {
  const { index } = useContext(PolicyContext)
  const { t, domainName, title } = useLabels()
  const dialog = useRef<HTMLDialogElement>(null)
  const [viewport, setViewport] = useState(window.innerWidth)
  const [layout, setLayout] = useState(initialSize)
  const [editing, edit] = useState<string>()
  const [showTree, setShowTree] = useState(false)
  const [history, setHistory] = useState<Visit[]>([])
  const [position, setPosition] = useState(0)
  const { symbol, place, references: backlinks, sample } = preview
  const [copied, setCopied] = useState<boolean>()
  const small = viewport < 700
  const width = small ? viewport : limit(layout.width || Math.min(1140, viewport * .73), 660, viewport)
  const tree = small ? width : limit(layout.tree, 170, Math.min(445, width - 350))
  const visible = small ? showTree : !layout.hidden
  const initial = index?.symbols.get(symbol)
  const target = place && place.end <= (index?.files.get(place.file)?.source.length ?? -1)
    ? place : initial ?? index?.symbols.get("file.registry.yaml")
  const visit = history[position]
  const current = visit && visit.file === target?.file && visit.offset === target.offset ? visit : target
  // A browser history jump can leave the drawer's own back/forward stack.
  useLayoutEffect(() => {
    if (visit && current !== visit) {
      setHistory([])
      setPosition(0)
    }
  }, [visit, current])
  const file = current && index?.files.get(current.file)
  const [folds, setFolds] = useState(new Map<string, Set<number>>())
  const folded = (current && folds.get(current.file)) ?? new Set<number>()
  function setFolded(lines: Set<number>) {
    if (current) setFolds(prev => new Map(prev).set(current.file, lines))
  }
  function toggleFold(line: number) {
    const next = new Set(folded)
    if (!next.delete(line)) next.add(line)
    setFolded(next)
  }
  useLayoutEffect(() => setFolds(new Map()), [index])
  useLayoutEffect(() => {
    if (!file || !current) return
    const line = lineNumber(file, current)
    // A symbol jump should expose its definition. Opening a file keeps its first block folded.
    setFolds(prev => {
      const old = prev.get(current.file)
      if (!old?.size) return prev
      const next = new Set(old)
      for (const start of old) {
        const end = file.folds.get(start)
        if (end && line <= end && (start < line || (start === line && current.end > current.offset))) next.delete(start)
      }
      return next.size === old.size ? prev : new Map(prev).set(current.file, next)
    })
  }, [file, current])
  const scenario = domain.groups.find(s => s.source === current?.file)
  const incoming = useMemo(() => {
    if (!index || !current) return []
    if (backlinks && backlinks !== "*") return index.refs.get(backlinks) ?? []
    return [...index.refs].flatMap(([key, refs]) => index.symbols.get(key)?.file === current.file ? refs : [])
  }, [current, index, backlinks])
  const request = useMemo(() => {
    try { return JSON.parse(source) } catch { return undefined }
  }, [source])

  useLayoutEffect(() => {
    const resize = () => setViewport(window.innerWidth)
    window.addEventListener("resize", resize)
    return () => window.removeEventListener("resize", resize)
  }, [])
  useEffect(() => {
    try { localStorage.setItem(key, JSON.stringify(layout)) } catch { /* Optional. */ }
  }, [layout])
  useEffect(() => {
    if (copied === undefined) return
    const timer = setTimeout(() => setCopied(undefined), 1800)
    return () => clearTimeout(timer)
  }, [copied])
  function clear(place?: Place) {
    change({ place, references: undefined, sample: undefined })
    setShowTree(false)
    setCopied(undefined)
  }
  function navigate(where: Place, origin?: Token) {
    const scroll = dialog.current?.querySelector(".source-scroll")?.scrollTop
    const before = { ...current!, ...origin, scroll }
    const stack = [...history.slice(0, position), before, where].slice(-60)
    setHistory(stack)
    setPosition(stack.length - 1)
    clear(where)
  }
  function move(step: number) {
    const scroll = dialog.current?.querySelector(".source-scroll")?.scrollTop
    setHistory(history.map((item, i) => i === position ? { ...item, scroll } : item))
    setPosition(position + step)
    clear(history[position + step])
  }
  function reload() {
    clear()
    setHistory([])
    setPosition(0)
    refresh()
  }
  async function copy(text: string) {
    try { await navigator.clipboard.writeText(text); setCopied(true) } catch { setCopied(false) }
  }
  useEffect(() => {
    const navigateByKey = (event: KeyboardEvent) => {
      if (!event.altKey || !["ArrowLeft", "ArrowRight"].includes(event.key)) return
      event.preventDefault()
      if (event.key === "ArrowLeft" && position > 0) move(-1)
      if (event.key === "ArrowRight" && position < history.length - 1) move(1)
    }
    window.addEventListener("keydown", navigateByKey)
    return () => window.removeEventListener("keydown", navigateByKey)
  }, [history, position])
  const treeLabel = visible ? t("Hide files", "隐藏目录") : t("Show files", "显示目录")
  const version = isResourceView(current?.file) ? domain.catalogRevision : undefined
  const isEditing = !!tryDraft && editing === current?.file
  return <DesignDialog className="source-drawer" dialogRef={dialog} close={close}
    title={t("Policy explorer", "策略浏览器") + " · " + domainName(domain)} style={{ width }}>
    {!small && <VerticalResizeDivider reset={() => setLayout({ ...layout, width: 0 })} label={t("Resize drawer", "调整抽屉宽度")} width={width} min={660} max={viewport}
      side={-1} set={width => setLayout({ ...layout, width })}/>}
    {!index || !current || !file ? failed
      ? <div className="empty" role="alert"><DesignButton onClick={reload}>{t("Could not load files. Retry", "读取失败，点击重试")}</DesignButton></div>
      : <Loading>{t("Loading policy…", "正在读取策略…")}</Loading> :
    <div className="source-body">
      {visible && <div className="source-tree" style={{ width: tree }}>
        <Directory index={index} current={current.file} select={navigate}/>
        {!small && <VerticalResizeDivider reset={() => setLayout({ ...layout, tree: 242 })} label={t("Resize directory", "调整目录宽度")} width={tree} min={170}
          max={Math.min(445, width - 350)} set={tree => setLayout({ ...layout, tree })}/>}
      </div>}
      <section className="source-body-main">
        <div className="source-toolbar">
          <DesignIconButton label={treeLabel} aria-expanded={visible}
            onClick={() => small ? setShowTree(!showTree) : setLayout({ ...layout, hidden: !layout.hidden })}><PanelLeft/></DesignIconButton>
          <DesignIconButton label={t("Back", "返回上一处")} disabled={position === 0} onClick={() => move(-1)}><ArrowLeft/></DesignIconButton>
          <DesignIconButton label={t("Forward", "前进")} disabled={position >= history.length - 1} onClick={() => move(1)}><ArrowRight/></DesignIconButton>
          <code title={current.file}>{current.file}</code>
          {!isEditing && file.folds.size > 0 && <>
            <DesignIconButton label={t("Collapse all", "全部折叠")} disabled={folded.size === file.folds.size}
              onClick={() => setFolded(new Set(file.folds.keys()))}><FoldVertical/></DesignIconButton>
            <DesignIconButton label={t("Expand all", "全部展开")} disabled={!folded.size}
              onClick={() => setFolded(new Set())}><UnfoldVertical/></DesignIconButton>
          </>}
          {tryDraft && !isEditing && !isResourceView(current.file) && <DesignButton disabled={busy}
            onClick={() => edit(current.file)}>{t("Edit", "编辑")}</DesignButton>}
          <DesignIconButton label={t("Find references", "查看引用")} disabled={!incoming.length} aria-expanded={!!backlinks}
            onClick={() => change({ references: backlinks ? "" : "*", sample: undefined })}><Link2/>{incoming.length}</DesignIconButton>
          {offline ? <ReloadProject busy={busy} dirty={dirty || isEditing}/> :
            <DesignIconButton label={t("Refresh files", "刷新策略文件")} onClick={reload}><RefreshCw/></DesignIconButton>}
          <DesignIconButton label={t("Copy YAML", "复制源码")} onClick={() => copy(file.source)}><Copy/></DesignIconButton>
        </div>
        <div className="source-status">
          <Reference topic={referenceTopic(current.file)}>{t("Syntax", "语法文档")}</Reference>
          {!isEditing && <span>{current.file === contractsView ? t("Public contracts · Read only", "公开契约 · 只读") : t("Read only", "只读")}</span>}
          <span>{t("Line", "行")} {lineNumber(file, current)}</span>
          {copied !== undefined && <span role="status">{copied ? <><Check size={12}/>{t("Copied", "已复制")}</> : t("Copy failed", "复制失败")}</span>}
          {scenario && <button disabled={busy} onClick={() => choose(scenario)}><Play size={13}/>{title(scenario)}</button>}
          {version && <button title={t("Copy catalog revision", "复制资源目录版本") + " · " + version} onClick={() => copy(version)}>
            <code>{t("Revision", "版本")} {version.slice(0, 10)}</code>
          </button>}
          {run?.record && <button className="run-version" title={t("Copy policy revision", "复制策略版本") + " · " + run.record.revision}
            onClick={() => copy(run.record!.revision)}><code>{t("Run", "执行版本")} {run.record.revision.slice(0, 8)}</code></button>}
        </div>
        {(!initial || file.invalid || (!offline && !index.files.has("resources.yaml") && !index.files.has(contractsView))) && <p className="drawer-warning" role="status">
          {file.invalid ? t("Invalid YAML. Some links are unavailable.", "YAML 格式有误，部分链接不可用。")
            : !initial ? t("Definition not found in current files.", "在当前文件中未找到定义。")
            : t("Resource file unavailable.", "资源文件不可用。")}
        </p>}
        {backlinks && <div className="references">
          <div>{t("References", "引用位置")} · {backlinks === "*" ? current.file : backlinks}
            <DesignIconButton label={t("Close references", "关闭引用")} onClick={() => change({ references: "" })}><X/></DesignIconButton></div>
          {incoming.map(ref => {
            const sourceFile = index.files.get(ref.file)!
            const line = lineNumber(sourceFile, ref)
            return <button key={ref.file + ref.offset} onClick={() => navigate(ref)}>
              <code>{ref.file}:{line}</code><span>{sourceFile.source.split("\n")[line - 1].trim()}</span>
            </button>
          })}
        </div>}
        {sample && <Sample key={sample} table={sample} close={() => change({ sample: "" })}/>}
        {isEditing ? <PolicyEdit key={current.file} file={current.file} busy={busy}
          cancel={() => edit(undefined)} original={original?.files.get(current.file)?.source ?? file.source}
          source={file.source} run={value => tryDraft(current.file, value)}/> : <SourceView index={index} current={current} file={file} jump={navigate} request={request}
          folded={folded} toggle={toggleFold}
          preview={sample => change({ sample, references: "" })}
          references={references => change({ references, sample: "" })}/>}
      </section>
    </div>}
  </DesignDialog>
}
