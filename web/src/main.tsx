import "./tokens.css"
import { formatDateTime } from "./utils/dateTimeFormat"
import { usePreference, useTheme } from "./preferences"
import { DesignSearchInput } from "./components/DesignInput"
import { DesignAlert, DesignBadge, DesignButton, DesignDialog, DesignIconButton, DesignSelect, Loading, TooltipProvider } from "./components/design"
import { VerticalResizeDivider, limit } from "./components/VerticalResizeDivider"
import { lazy, Suspense, useEffect, useRef, useState, useLayoutEffect } from "react"
import { createRoot } from "react-dom/client"
import {
  Bot, Box, Braces, Check, ChevronDown, ChevronRight, CodeXml, FileCode2, FolderCode, Globe, History,
  Landmark, LoaderCircle, LockKeyhole, Menu, Play, RotateCcw, ShieldCheck, SlidersHorizontal,
  Terminal, Trash2, ChevronLeft, Monitor, Sun, Moon,
} from "lucide-react"
import logo from "../../assets/brand/codel-logo.png"
import { checkRequest, isEdited } from "./request"
import {
  filterLibrary, format, Language, pretty, useLabels,
  type Catalog, type Progress, type Run, type Selection,
} from "./model"
import Result from "./Result"
import { DockerStatus, readJob } from "./DockerStatus"
import { PolicyContext, Source, usePolicies } from "./links"
import type { PolicyIndex } from "./policyIndex"
import "./style.css"

const PolicyDrawer = lazy(() => import("./PolicyDrawer"))
const Editor = lazy(() => import("./Editor"))
const isMac = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform)

const icons: Record<string, typeof Bot> = {
  risk: Landmark, fraud: ShieldCheck, security: LockKeyhole, "agent-governance": Bot,
}

type LibraryProps = {
  docker: boolean
  catalog: Catalog
  selected: Selection
  choose: (next: Selection) => void
  preview: (selection: Selection) => void
  busy: boolean
  query: string
  setQuery: (value: string) => void
  indexes: Record<string, PolicyIndex>
  driver: string
  setDriver: (value: string) => void
  resource: string
  setResource: (value: string) => void
  filterOpen: boolean
  setFilterOpen: (value: boolean) => void
}

function Library({
  docker, catalog, selected, choose, preview, busy, query, setQuery, driver, setDriver, indexes, resource, setResource, filterOpen, setFilterOpen,
}: LibraryProps) {
  const { t, domainName, title, name, label, plural } = useLabels()
  const [open, setOpen] = useState(selected.domain.id)
  useEffect(() => { setOpen(selected.domain.id) }, [selected.domain])
  const { domains, drivers, resources, external, filtered, search, count, total } =
    filterLibrary(catalog, indexes, { docker, query, resource, driver })
  const showDocker = !docker && domains.some(d => d.groups.some(g => g.scenario.containers.length))
  const hidden = filtered && !domains.some(d => d.groups.some(g => g.cases.includes(selected.example)))
  const filterActive = filterOpen || !!resource || !!driver

  function toggleFilter() {
    if (filterActive) {
      setFilterOpen(false)
      setResource(""); setDriver("")
    } else {
      setFilterOpen(true)
    }
  }

  return <aside>
    <h2>{t("Scenarios", "场景库")}</h2>
    <DesignSearchInput value={query} aria-label={t("Search cases", "搜索用例")}
      placeholder={t("Search cases…", "搜索用例…")} onChange={e => setQuery(e.target.value)}>
      <DesignIconButton
        label={filterActive ? t("Close and clear filters", "关闭并清除筛选") : t("Filter by resource or provider", "按资源或提供方筛选")}
        aria-expanded={filterActive} onClick={toggleFilter}><SlidersHorizontal size={15}/></DesignIconButton>
    </DesignSearchInput>
    {filterActive && <>
      <DesignSelect value={resource} label={t("Resource type", "资源类型")} onChange={setResource}
        options={[["", t("All resource types", "全部资源类型")], ...resources.map((key): [string, string] => [key, label(key)])]}/>
      <DesignSelect value={driver} label={t("Provider type", "提供方类型")} onChange={setDriver}
        options={[["", t("All providers", "全部提供方")], ...drivers.map((key): [string, string] =>
          [key, !docker && external.has(key) ? label(key) + " · Docker" : label(key)])]}/>
    </>}
    {showDocker ? <p className="filtered-note" role="status">
      {t("Selecting a Docker case switches modes. Containers start only when you run it.", "选择标有 Docker 的用例会切换模式。点击运行后才会启动容器。")}
    </p> : hidden && <p className="filtered-note" role="status">{t("Current case is outside the filters. Your request is preserved.", "当前用例不在筛选结果中，已保留请求。")}</p>}
    <nav>
      {domains.map(({ domain, groups }) => {
        const Icon = icons[domain.id] ?? FolderCode
        const expanded = filtered || domain.id === open
        return <div key={domain.id} className="group">
          <button className="domain" aria-expanded={expanded} disabled={filtered}
            onClick={() => setOpen(expanded ? "" : domain.id)}>
            <Icon size={17}/>{domainName(domain)}{expanded ? <ChevronDown/> : <ChevronRight/>}
          </button>
          {expanded && <div className="scenarios">{groups.map(({ scenario, cases }) =>
            <div key={scenario.pipeline}>
              <div className="scenario-row">
                <button aria-current={scenario === selected.scenario ? "true" : undefined}
                  disabled={busy} onClick={() => choose({ domain, scenario, example: cases[0] })}>
                  <span>{title(scenario)}
                    {!docker && scenario.containers.length > 0 && <span className="docker-required">
                      <Box size={12}/>Docker · {scenario.containers.map(label).join(", ")}
                    </span>}
                  </span><small>{cases.length}</small>
                </button>
                <DesignIconButton className="peek" aria-haspopup="dialog" label={t("View policy", "查看策略") + " · " + scenario.pipeline}
                  onClick={() => preview({ domain, scenario, example: cases[0] })}><FileCode2 size={14}/></DesignIconButton>
              </div>
              {!!search && <div className="matched-cases">{cases.map(c =>
                <button key={c.id} disabled={busy} aria-current={c === selected.example ? "true" : undefined}
                  onClick={() => choose({ domain, scenario, example: c })}>
                  <span>{name(c)}</span>
                  <DesignBadge value={c.expected.outcome}/>
                </button>)}</div>}
            </div>)}</div>}
        </div>
      })}
      {!count && <div className="no-matches">
        <p>{t("No matching cases", "没有匹配的用例")}</p>
        <DesignButton className="outline" onClick={() => { setQuery(""); setResource(""); setDriver(""); setFilterOpen(false) }}>
          <RotateCcw size={13}/>{t("Clear filters", "清除筛选")}
        </DesignButton>
      </div>}
    </nav>
    <div className="local" role="status">
      {filtered ? <SlidersHorizontal size={15}/> : docker ? <Box size={15}/> : <Terminal size={15}/>}
      {filtered ? `${count} / ${total}` : count} {docker || filtered ? plural(total, "case", "cases", "个用例") : plural(count, "local case", "local cases", "个本地用例")}
    </div>
  </aside>
}

function Simulator({ catalog }: { catalog: Catalog }) {
  const [mode, setMode] = useState("local")
  const [progress, setProgress] = useState<Progress>()
  const docker = mode === "docker"
  const { t, title, hint, name, domainName, plural } = useLabels()
  const [savedWidth, saveWidth] = usePreference("codel.library.width", "264")
  const [folded, setFolded] = usePreference("codel.library.folded", "false")
  const [confirmClear, setConfirmClear] = useState(false)
  const [viewport, resize] = useState(window.innerWidth)
  useEffect(() => {
    const update = () => resize(window.innerWidth)
    window.addEventListener("resize", update)
    return () => window.removeEventListener("resize", update)
  }, [])
  const collapsed = folded === "true"
  const max = Math.min(416, viewport - 760)
  const width = limit(Number(savedWidth) || 264, 210, Math.max(210, max))
  const first = catalog.domains[0]
  const initial = first.groups.find(group => !group.containers.length)!
  const [selected, setSelected] = useState<Selection>({
    domain: first, scenario: initial, example: initial.examples[0],
  })
  const { domain, scenario, example } = selected
  const original = pretty(example.request)
  const [source, setSource] = useState(original)
  const [busy, setBusy] = useState(false)
  const [run, setRun] = useState<Run>()
  const [history, setHistory] = useState<Run[]>([])
  const [drawer, setDrawer] = useState<"history" | "library">()
  const [preview, setPreview] = useState<{symbol: string; run?: Run; selection?: Selection}>()
  const showSource = (symbol?: string, run?: Run) => setPreview(symbol ? { symbol, run } : undefined)
  const [driver, setDriver] = useState("")
  const previewDomain = preview?.selection?.domain ?? domain
  const policies = usePolicies(catalog.domains, previewDomain.id)
  const [query, setQuery] = useState("")
  const [resource, setResource] = useState("")
  const [filterOpen, setFilterOpen] = useState(false)
  const inFlight = useRef(false)
  const resultAnchor = useRef<HTMLDivElement>(null)
  const { error: inputError, edited, stale } = checkRequest(source, example.request, run?.source)
  const index = scenario.examples.indexOf(example)

  function choose(selection: Selection, previous?: Run) {
    setDrawer(undefined)
    if (busy || (!previous && selection.example === example)) return
    if (previous) setMode(previous.mode)
    else if (selection.scenario.containers.length) setMode("docker")
    setSelected(selection)
    setSource(previous?.source ?? pretty(selection.example.request))
    setRun(previous)
  }

  function switchMode(value: string) {
    if (busy || value === mode) return
    setMode(value)
    setDriver(""); setResource(""); setRun(undefined)
    if (value === "local" && scenario.containers.length) {
      const fallback = domain.groups.find(group => !group.containers.length)!
      choose({ domain, scenario: fallback, example: fallback.examples[0] })
    }
  }

  // Wait until the result has its final height before calculating the scroll target.
  const revealResult = useRef(false)
  useEffect(() => {
    if (revealResult.current && window.matchMedia("(max-width: 760px)").matches) {
      const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches
      resultAnchor.current?.scrollIntoView({ behavior: reduced ? "auto" : "smooth", block: "start" })
    }
    revealResult.current = false
  }, [run])

  async function submit(fromUser = false) {
    if (inFlight.current || busy || inputError) return
    inFlight.current = true
    setBusy(true)
    const next: Run = {
      domain, scenario, example, source, mode, checks: [],
      id: crypto.randomUUID(), time: formatDateTime(),
    }
    try {
      if (docker) setProgress({ services: [] })
      const response = await fetch("/api/run", {
        method: "POST", headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ domain: domain.id, pipeline: scenario.pipeline, case: example.id, source, mode }),
      })
      if (response.ok) Object.assign(next, docker ? await readJob(response, setProgress) : await response.json())
      else next.status = response.status
    } catch { next.status = 0 }
    setProgress(undefined)
    revealResult.current = fromUser
    setRun(next)
    setHistory(old => [next, ...old].slice(0, 20))
    setBusy(false)
    inFlight.current = false
  }
  const submitRef = useRef(submit)
  submitRef.current = submit
  useEffect(() => { void submitRef.current(false) }, [])

  const library = <Library
    docker={docker} catalog={catalog} selected={selected} choose={choose} busy={busy}
    preview={selection => {
      setDrawer(undefined)
      setPreview({ symbol: "pipeline." + selection.scenario.pipeline, selection: selection.scenario === scenario ? undefined : selection })
    }}
    query={query} setQuery={setQuery} resource={resource} setResource={setResource}
    indexes={policies.indexes} driver={driver} setDriver={setDriver}
    filterOpen={filterOpen} setFilterOpen={setFilterOpen}
  />
  const historyLabel = t("Run history", "运行历史")
  const policyLabel = t("View policy", "查看策略")
  const pipeline = "pipeline." + scenario.pipeline
  return <PolicyContext.Provider value={{ index: policies.indexes[domain.id], open: showSource }}>
    <div className="layout">
    <div className="desktop" style={{ width: collapsed ? 0 : width }}>
      <div className="sidebar-edge">
        <DesignIconButton className="fold" label={collapsed ? t("Show scenarios", "展开场景库") : t("Hide scenarios", "收起场景库")}
          aria-expanded={!collapsed} aria-controls="scenario-library" onClick={() => setFolded(String(!collapsed))}>
          {collapsed ? <ChevronRight size={14}/> : <ChevronLeft size={14}/>}
        </DesignIconButton>
        {!collapsed && <VerticalResizeDivider label={t("Resize scenarios", "调整场景库宽度")} width={width}
          min={210} max={Math.max(210, max)} set={n => saveWidth(String(n))} reset={() => saveWidth("264")}/>}
      </div>
      <div id="scenario-library" hidden={collapsed}>{library}</div>
    </div>
    <main>
      <div className="breadcrumbs">
        <button className="mobile" aria-haspopup="dialog" onClick={() => setDrawer("library")}><Menu size={16}/>{t("Scenarios", "场景库")}</button>
        <Source to="file.registry.yaml">{domainName(domain)}</Source><ChevronRight size={14}/>
        <Source to={pipeline}><code>{scenario.pipeline}</code></Source>
        <div className="run-mode">
          <DesignSelect compact disabled={busy} label={t("Run mode", "运行模式")} value={mode}
            icon={docker ? <Box size={16}/> : <Terminal size={16}/>} onChange={switchMode}
            options={[["local", t("Local", "本地")], ["docker", "Docker"]]}/>
        </div>
        <button className="history" aria-haspopup="dialog" title={historyLabel} aria-label={`${historyLabel} (${history.length})`}
          disabled={busy} onClick={() => setDrawer("history")}>
          <History size={16}/><span className="history-label">{historyLabel}</span> <small>{history.length}</small>
        </button>
      </div>
      <div className="heading">
        <h2>{title(scenario)}</h2>
        <DesignButton className="outline" aria-haspopup="dialog" onClick={() => showSource(pipeline)}><FolderCode size={16}/>{policyLabel}</DesignButton>
      </div>
      <p className="hint">{hint(scenario)}</p>
      {docker && <DockerStatus scenario={scenario} progress={progress} run={run}/>}
      <div className="workspace">
        <section className="panel request" aria-busy={busy}>
          <div className="panel-title"><h2><Braces size={18}/>{t("Request", "构造请求")}</h2>
            <span className="expected">{t("Expected", "预期")} <DesignBadge value={example.expected.outcome}/></span>
          </div>
          <div className="presets">
            <h3>{t("Test cases", "测试用例")} <small>{scenario.examples.length}</small></h3>
            <div className="chips">{scenario.examples.map(c => <button key={c.id} disabled={busy}
              aria-pressed={c === example} onClick={() => choose({ domain, scenario, example: c })}>
              {c === example && <Check size={14}/>}{name(c)}
            </button>)}</div>
            {scenario.stateful && index > 0 && <p>{plural(index, "Replays 1 earlier step in fresh state.", `Replays ${index} earlier steps in fresh state.`, `在独立环境中先执行前 ${index} 步。`)}</p>}
          </div>
          <div className="json-head">
            <h3>{t("Request body", "请求体")} <Source to="file.input-schema.yaml"><small>{t("Schema", "输入结构")}</small></Source></h3>
            <div className="tools">
              <DesignButton variant="ghost" disabled={busy || !!inputError} onClick={() => setSource(format(source))}><CodeXml/>{t("Format", "格式化")}</DesignButton>
              <DesignButton variant="ghost" disabled={busy || source === original} onClick={() => setSource(original)}><RotateCcw/>{t("Reset", "重置")}</DesignButton>
            </div>
          </div>
          <Suspense fallback={<Loading>{t("Loading editor…", "正在加载编辑器…")}</Loading>}>
            <Editor key={scenario.pipeline + example.id} source={source} onChange={setSource}
              onRun={() => void submitRef.current(true)} busy={busy} label={t("JSON request", "JSON 请求")}/>
          </Suspense>
          {inputError ? <DesignAlert danger>{inputError === "json" ? t("Invalid JSON. Check quotes, commas and brackets.", "JSON 无效，请检查引号、逗号和括号。")
            : t("Enter a JSON object.", "请输入 JSON 对象。")}</DesignAlert>
            : edited && <p>{t("Edited requests skip the expected result check.", "已编辑的请求将跳过预期结果核对。")}</p>}
          <DesignButton variant="primary" onClick={() => void submit(true)} disabled={busy || !!inputError}>
            {busy ? <LoaderCircle className="spin" size={17}/> : <Play size={16} fill="currentColor"/>}
            {busy ? t("Running…", "运行中…") : t("Run simulation", "运行模拟")}
            {!busy && <kbd className="shortcut">{isMac ? "⌘↵" : "Ctrl+↵"}</kbd>}
          </DesignButton>
        </section>
        <div className="result-slot" ref={resultAnchor}>
          <Result key={scenario.pipeline} run={run} runs={history} busy={busy}
            stale={stale} restore={() => setSource(run!.source)}/>
        </div>
      </div>
      <footer><ShieldCheck size={15}/>{docker ? t("Temporary containers are removed after each run. Kafka messages stay in the local broker. HTTP actions use a local mock.", "每次运行后自动清理临时容器。Kafka 消息仅投递到本地代理，HTTP 动作使用本地模拟服务。")
        : t("Local simulation with synthetic data. Actions are returned without delivery.", "使用本地模拟数据运行，动作仅展示，不会发送。")}</footer>
    </main>
    {drawer && <DesignDialog className={drawer === "library" ? "library-dialog" : "history-dialog"} close={() => setDrawer(undefined)} title={drawer === "library" ? t("Scenarios", "场景库") : historyLabel}>
      {drawer === "library" ? library :
        <div className="records">
          {history.map(item => {
            const itemEdited = isEdited(item.source, item.example.request)
            const elapsed = item.record?.profile.events.find(e => e.kind === "decision")?.elapsed_us
            const subject = item.record?.facts.subject ?? item.record?.facts.operation
            const mismatch = item.checks.some(c => c.passed === false)
            return <button key={item.id} aria-current={item.id === run?.id ? "true" : undefined}
              onClick={() => choose(item, item)}>
              <span>
                {title(item.scenario)} · {name(item.example)}
                <small className="record-meta">
                  {item.time} · {item.mode === "docker" ? "Docker" : t("Local", "本地")}
                  {typeof subject === "string" && " · " + subject}
                  {elapsed != null && " · " + (elapsed / 1000).toFixed(2) + " ms"}
                  {itemEdited && ` · ${t("Edited", "已修改")}`}
                  {mismatch && ` · ${t("Mismatch", "与预期不符")}`}
                </small>
              </span>
              {item.record ? <DesignBadge value={item.record.result.Ok.outcome}/> : <span className="error">{t("Error", "错误")}</span>}
            </button>
          })}
          {history.length ? <DesignButton className="clear-history" variant="danger" onClick={() => setConfirmClear(true)}>
            <Trash2 size={15}/>{t("Clear history", "清空历史")}
          </DesignButton> : <p>{t("No runs yet.", "暂无记录。")}</p>}
        </div>}
    </DesignDialog>}
    {confirmClear && <DesignDialog confirm title={t("Clear history?", "清空运行历史？")} className="confirm"
      close={() => setConfirmClear(false)}>
      <p>{t("This removes all saved runs in this tab. The current request and result will stay open.", "将清空本标签页的历史记录，保留当前请求和结果。")}</p>
      <div className="tools">
        <DesignButton onClick={() => setConfirmClear(false)}>{t("Cancel", "取消")}</DesignButton>
        <DesignButton variant="danger" onClick={() => { setHistory([]); setConfirmClear(false); setDrawer(undefined) }}>
          {t("Clear history", "清空历史")}
        </DesignButton>
      </div>
    </DesignDialog>}
    {preview && <Suspense fallback={<span role="status">{t("Opening policy…", "正在打开策略…")}</span>}>
      <PolicyContext.Provider value={{ index: policies.index, open: showSource }}>
      <PolicyDrawer symbol={preview.symbol} domain={previewDomain} failed={policies.failed} refresh={policies.refresh}
        busy={busy} run={preview.run ?? (stale || preview.selection ? undefined : run)}
        source={preview.selection ? pretty(preview.selection.example.request) : preview.run?.source ?? source}
        close={() => showSource(undefined)}
        choose={target => {
          showSource(undefined)
          if (target !== scenario) {
            setQuery(""); setResource(""); setDriver("")
            choose({ domain: previewDomain, scenario: target, example: preview.selection?.scenario === target ? preview.selection.example : target.examples[0] })
          }
        }}/>
      </PolicyContext.Provider>
    </Suspense>}
    </div>
  </PolicyContext.Provider>
}

function App() {
  const [lang, setLang] = usePreference("codel.language", "en-US", ["en-US", "zh-CN"])
  return <Language.Provider value={lang}><TooltipProvider delayDuration={300}>
    <Workspace lang={lang} setLang={setLang}/>
  </TooltipProvider></Language.Provider>
}

function Workspace({ lang, setLang }: { lang: string; setLang: (lang: string) => void }) {
  const [theme, setTheme] = useTheme()
  const { t } = useLabels()
  const [catalog, setCatalog] = useState<Catalog>()
  const [failed, setFailed] = useState(false)
  const heading = t("Policy simulator", "策略模拟器")
  const ThemeIcon = theme === "system" ? Monitor : theme === "dark" ? Moon : Sun
  useLayoutEffect(() => {
    document.documentElement.lang = lang
    document.title = heading + " · Codel"
  }, [lang, heading])
  useEffect(() => {
    fetch("/api/catalog").then(r => { if (!r.ok) throw Error(); return r.json() })
      .then(setCatalog).catch(() => setFailed(true))
  }, [])
  return <>
    <header>
      <img src={logo} alt="Codel" width="96" height="32"/>
      <h1>{heading}</h1>
      {catalog && <code>{catalog.version}</code>}
      <DesignSelect compact icon={<ThemeIcon size={16}/>} label={t("Theme", "主题")} value={theme} onChange={setTheme}
        options={[["system", t("System", "跟随系统")], ["light", t("Light", "浅色")], ["dark", t("Dark", "深色")]]}/>
      <DesignSelect compact icon={<Globe size={16}/>} label={t("Language", "语言")} value={lang} onChange={setLang}
        options={[["en-US", "English"], ["zh-CN", "简体中文"]]}/>
    </header>
    {catalog ? <Simulator catalog={catalog}/> : failed ?
      <div className="empty" role="alert"><DesignButton onClick={() => location.reload()}>{t("Cannot load scenarios. Retry", "场景加载失败，点击重试")}</DesignButton></div>
      : <Loading>{t("Loading scenarios…", "正在加载场景…")}</Loading>}
  </>
}
createRoot(document.getElementById("root")!).render(<App/>)
