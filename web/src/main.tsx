import { api, offline } from "./api"
import { ProjectInfo } from "./Offline"
import "./tokens.css"
import { formatDateTime } from "./utils/dateTimeFormat"
import { readTab, saveTab } from "./tabState"
import { useDisplayPreference, usePreference, useTheme } from "./preferences"
import { DesignSearchInput } from "./components/DesignInput"
import { DesignAlert, DesignBadge, DesignButton, DesignDialog, DesignIconButton, DesignSelect, Loading, TooltipProvider } from "./components/design"
import { VerticalResizeDivider, limit } from "./components/VerticalResizeDivider"
import { lazy, Suspense, useEffect, useRef, useState, useMemo, useLayoutEffect } from "react"
import { createRoot } from "react-dom/client"
import {
  Bot, Box, Braces, Check, ChevronDown, ChevronRight, CodeXml, FileCode2, FolderCode, Globe, History,
  Landmark, LoaderCircle, LockKeyhole, Menu, Play, RotateCcw, ShieldCheck, SlidersHorizontal,
  BookOpen, FileCode, X, Terminal, Trash2, Database, ChevronLeft, Monitor, Sun, Moon,
} from "lucide-react"
import logo from "../../assets/brand/codel-logo.png"
import { checkRequest, formatJson, isEdited } from "./request"
import {
  filterLibrary, Language, pretty, useLabels,
  type Catalog, type Overrides, type Progress, type Run, type Selection,
} from "./model"
import { useUpgrade } from "./Upgrade"
import CaseCheck from "./CaseCheck"
import Result from "./Result"
import { MenuContext, readRoute, routeHash, scenarioMode, type Route, type ResultTab } from "./navigation"
import { DockerStatus, readJob } from "./DockerStatus"
import { PolicyContext, Source, usePolicies } from "./links"
import { indexPolicy, type PolicyIndex } from "./policyIndex"
import { SessionBar, useSession } from "./session"
import "./style.css"
import "./analysis.css"
import "./trace.css"
import "./playground.css"

const PlaygroundGuide = lazy(() => import("./PlaygroundGuide"))

const ResourcesPage = lazy(() => import("./ResourcesPage"))
const WhatIf = lazy(() => import("./WhatIf"))

const PolicyDrawer = lazy(() => import("./PolicyDrawer"))
const Editor = lazy(() => import("./Editor"))
const isMac = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform)

const icons: Record<string, typeof Bot> = {
  risk: Landmark, fraud: ShieldCheck, security: LockKeyhole, "agent-governance": Bot,
}

type LibraryProps = {
  open: string
  setOpen: (id: string) => void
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
  open, setOpen, catalog, selected, choose, preview, busy, query, setQuery, driver, setDriver, indexes, resource, setResource, filterOpen, setFilterOpen,
}: LibraryProps) {
  const { t, domainName, title, name, label, plural } = useLabels()
  const { domains, drivers, resources, external, filtered, search, count, total } =
    filterLibrary(catalog, indexes, { query, resource, driver })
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
          [key, external.has(key) ? label(key) + " · Docker" : label(key)])]}/>
    </>}
    {hidden && <p className="filtered-note" role="status">{t("Current case is outside the filters. Your request is preserved.", "当前用例不在筛选结果中，已保留请求。")}</p>}
    <nav>
      {domains.map(({ domain, groups }) => {
        const Icon = domain.translations === false ? FolderCode : icons[domain.id] ?? FolderCode
        const expanded = filtered || domain.id === open
        return <div key={domain.id} className="group">
          <button className="domain" aria-expanded={expanded} disabled={filtered}
            onClick={() => setOpen(expanded ? "" : domain.id)}>
            <Icon size={17}/>{domainName(domain)}{expanded ? <ChevronDown/> : <ChevronRight/>}
          </button>
          {expanded && <div className="scenarios">{groups.map(({ scenario, cases }) =>
            <div key={scenario.pipeline + "/" + cases[0].id}>
              <div className="scenario-row">
                <button aria-current={scenario === selected.scenario ? "true" : undefined}
                  disabled={busy} onClick={() => choose({ domain, scenario, example: cases[0] })}>
                  <span>{title(scenario)}
                    {scenario.containers.length > 0 && <span className="docker-required">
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
                  {c.expected && <DesignBadge value={c.expected.outcome}/>}
                </button>)}</div>}
            </div>)}</div>}
        </div>
      })}
      {!domains.length && <div className="no-matches">
        <p>{t("No matching cases", "没有匹配的用例")}</p>
        <DesignButton className="outline" onClick={() => { setQuery(""); setResource(""); setDriver(""); setFilterOpen(false) }}>
          <RotateCcw size={13}/>{t("Clear filters", "清除筛选")}
        </DesignButton>
      </div>}
    </nav>
    <div className="local" role="status">
      {filtered ? <SlidersHorizontal size={15}/> : <Terminal size={15}/>}
      {filtered ? `${count} / ${total}` : count} {plural(total, "case", "cases", "个用例")}
    </div>
  </aside>
}

type HeaderProps = { page?: string; version?: string; navigate: (page?: string) => void }

function Playground({ catalog, renderHeader }: {
  catalog: Catalog; renderHeader: (props: HeaderProps) => React.ReactNode
}) {
  const session = useSession()
  const live = !!catalog.capabilities?.live && !catalog.capabilities?.simulator
  const allowDelivery = live && !!catalog.capabilities?.delivery
  const [restored] = useState(() => offline ? undefined : readTab(catalog))
  const [route, setRoute] = useState(() => readRoute(location.hash, catalog, restored, restored?.history))
  const { selected, page, mode, resultTab, guide, whatIf, drawer, preview, driver, resource, filterOpen } = route
  function update(patch: Partial<Route>) {
    setRoute(current => ({ ...current, ...patch }))
  }
  const setGuide = (guide?: number) => update({ guide, runtime: 0 })
  const setWhatIf = (whatIf: boolean) => update({ whatIf })
  const setDrawer = (drawer?: Route["drawer"]) => update({ drawer })
  const setPreview = (preview?: Route["preview"]) => update({ preview })
  const setResultTab = (resultTab: ResultTab) => update({ resultTab })
  const setDriver = (driver: string) => update({ driver })
  const setResource = (resource: string) => update({ resource })
  const setFilterOpen = (filterOpen: boolean) => update({ filterOpen })
  const sameDraft = restored?.example === selected.example && restored.mode === mode
  const initialRun = route.runId ? restored?.history.find(r => r.id === route.runId) : sameDraft ? restored?.run : undefined
  const [remember, keep] = useState(!!restored)
  const [storageError, setStorageError] = useState(false)
  const [tips, setTips] = usePreference("codel.playground.tips", "show", ["show", "hide"])
  const [fixtures, saveFixtures] = useState<Overrides>(sameDraft && restored.run === initialRun
    ? restored.fixtures : initialRun?.fixtures ?? restored?.fixtures ?? {})
  const [replacement, setReplacement] = useState<string>()
  const customized = Object.keys(fixtures).length
  const [progress, setProgress] = useState<Progress>()
  const docker = mode === "docker"
  const { t, title, name, plural } = useLabels()
  const heading = page === undefined ? "Codel Playground" : t("Resources", "资源管理") + " · Codel Playground"
  useLayoutEffect(() => { document.title = heading }, [heading])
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
  const { domain, scenario, example } = selected
  const original = example.source ?? pretty(example.request)
  const [source, setSource] = useState(sameDraft && restored.run === initialRun ? restored.source : initialRun?.source ?? original)
  const [running, setBusy] = useState(false)
  const busy = running || session.ending
  const [run, setRun] = useState<Run | undefined>(initialRun)
  const replaying = !running && (!!run?.replay || run?.evidence === "replay" || run?.evidence === "frozen")
  const testingDelivery = running ? !docker && !!progress : !!run?.deliveryTest
  const showDocker = docker || testingDelivery
  const [history, setHistory] = useState<Run[]>(restored?.history ?? [])
  useEffect(() => {
    if (!remember) return
    const ok = saveTab({ ...selected, run, history, source, fixtures, mode })
    setStorageError(!ok)
    if (!ok) keep(false)
  }, [remember, selected, run, history, source, fixtures, mode])
  const showSource = (symbol?: string, run?: Run) => setPreview(symbol ? { symbol, run } : undefined)
  const previewDomain = preview?.selection?.domain ?? domain
  const policies = usePolicies(catalog.domains, previewDomain.id)
  const [copies, saveCopies] = useState<Record<string, Run["draft"]>>({})
  const draft = run ? run.draft : copies[domain.id]
  const viewedDraft = preview?.run ? preview.run.draft : preview?.selection ? undefined : draft
  const displayed = useMemo(() => {
    const index = policies.index
    if (!index || !viewedDraft) return index
    return indexPolicy({ ...Object.fromEntries([...index.files].map(([name, file]) => [name, file.source])), ...viewedDraft })
  }, [policies.index, viewedDraft])
  function navigate(page?: string) {
    if (page === "") {
      const provider = policies.indexes[domain.id]?.dependencies(scenario.pipeline).find(d => d.provider)?.provider
      if (provider) page = domain.id + "/" + provider
    }
    update({ page, providerFilter: "", guide: undefined, whatIf: false, drawer: undefined })
  }
  const [query, setQuery] = useState("")
  const replace = useRef(true)
  const active = useRef(route)
  // A pasted link may only change the hash, without reloading the document.
  // Only new Local links run a built-in example. History traversal never submits.
  const openExample = useRef(!sameDraft && !initialRun && page === undefined && !docker)
  useLayoutEffect(() => {
    active.current = route
    const hash = routeHash(route)
    if (replace.current) window.history.replaceState({ playground: true }, "", hash)
    else if (hash !== location.hash) window.history.pushState({ playground: true }, "", hash)
    replace.current = false
  }, [route])
  useLayoutEffect(() => {
    function restoreLocation() {
      if (location.hash === routeHash(route)) return
      const next = readRoute(location.hash, catalog, selected, history)
      replace.current = true
      const fresh = !window.history.state?.playground
      if (next.page !== undefined) {
        // The Resources page has its own URL. Keep the Playground draft underneath it.
        setRoute({ ...route, page: next.page, providerFilter: next.providerFilter, preview: next.preview,
          guide: undefined, drawer: undefined, whatIf: false })
      } else {
        if (next.selected.example !== example || next.mode !== mode || next.runId !== route.runId) {
          const previous = history.find(r => r.example === next.selected.example && r.mode === next.mode &&
            (next.runId ? r.id === next.runId : !fresh))
          setSource(previous?.source ?? next.selected.example.source ?? pretty(next.selected.example.request))
          setRun(previous)
          if (previous) saveFixtures(previous.fixtures ?? {})
          openExample.current = fresh && !previous && next.mode === "local"
        } else if (fresh && !run && source === original && next.mode === "local") {
          openExample.current = true
        }
        setRoute(next)
      }
      setQuery("")
      setReplacement(undefined)
      setConfirmClear(false)
    }
    window.addEventListener("popstate", restoreLocation)
    window.addEventListener("hashchange", restoreLocation)
    return () => {
      window.removeEventListener("popstate", restoreLocation)
      window.removeEventListener("hashchange", restoreLocation)
    }
  }, [catalog, route, history, selected, mode, example, run, source, original])
  const inFlight = useRef(false)
  const resultAnchor = useRef<HTMLDivElement>(null)
  const { error: inputError, edited: changed, stale } = checkRequest(source, example.request, run?.source)
  const edited = source !== original && (offline ? !!inputError || formatJson(source) !== original : changed)
  const index = scenario.examples.indexOf(example)

  function choose(selection: Selection, previous?: Run) {
    setDrawer(undefined)
    if (busy || (!previous && selection.example === example)) return
    if (previous) saveFixtures(previous.fixtures ?? {})
    update({ selected: selection, group: selection.domain.id, runId: previous?.id, menus: {}, whatIf: false,
      mode: scenarioMode(selection),
      resultTab: selection.scenario === scenario ? resultTab : "overview" })
    setSource(previous?.source ?? selection.example.source ?? pretty(selection.example.request))
    setRun(previous)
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

  const upgrade = useUpgrade(catalog)
  const missing = upgrade.full ? undefined : scenario.missingConnectors?.join(", ")
  const noKafka = !upgrade.full && scenario.kafka && scenario.kafkaDisabled
  async function submit(fromUser = false, overlay = draft, ignoreRecord = false, deliver = false,
    action?: "replay" | "history" | "frozen" | "delivery", upgraded = false) {
    const replay = action === "frozen" ? "replay" : action === "delivery" ? undefined : action
    const useSavedRun = action === "history" || action === "frozen"
    const deliveryTest = action === "delivery"
    const stream = !replay && (docker || deliveryTest)
    if (!upgraded && !replay && (missing || (deliveryTest && noKafka))) {
      if (fromUser && !busy && !inputError) upgrade.request(missing || "Kafka", () => {
        if (active.current.selected.example === example) void submit(true, overlay, ignoreRecord, deliver, action, true)
      })
      return
    }
    if (useSavedRun && !run?.runId) return
    if (deliver && (!allowDelivery || !confirm(t("Run with live resources and send the resulting actions?", "将使用实际资源执行并投递本次动作，确认继续吗？")))) return
    if (inFlight.current || busy || inputError) return
    if (overlay && !Object.keys(overlay).length) overlay = undefined
    saveCopies(old => ({ ...old, [domain.id]: overlay }))
    inFlight.current = true
    setBusy(true)
    const next: Run = {
      domain, scenario, example, source, mode, fixtures, draft: overlay, ignoreRecord, replay, deliveryTest, checks: [],
      id: crypto.randomUUID(), time: formatDateTime(),
    }
    try {
      if (stream) setProgress({ services: [] })
      const response = await api("/api/v1/run", {
        method: "POST", headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ domain: domain.id, pipeline: scenario.pipeline, case: example.id, source,
          mode: replay ?? (stream ? "docker" : mode), runId: useSavedRun ? run?.runId : undefined,
          fixtures: replay ? undefined : fixtures, draft: overlay, ignoreRecord, live: live && !replay, deliver,
          session: stream ? session.start() : undefined }),
      })
      if (response.ok) Object.assign(next, stream ? await readJob(response, setProgress) : await response.json())
      else next.status = response.status
    } catch { next.status = 0 }
    if (stream && session.reuse) await session.sync()
    setProgress(undefined)
    // The user can navigate back while an asynchronous run is completing.
    if (active.current.selected.example === example && active.current.mode === mode && active.current.runId === route.runId) {
      revealResult.current = fromUser
      setRun(next)
      if (route.runId) update({ runId: undefined })
    }
    setHistory(old => [next, ...old].slice(0, 20))
    setBusy(false)
    inFlight.current = false
  }
  const pendingReplay = useRef<Run | undefined>(undefined)
  const submitRef = useRef(submit)
  submitRef.current = submit
  useEffect(() => {
    if (run && pendingReplay.current === run) {
      pendingReplay.current = undefined
      void submitRef.current(true, run.draft, false, false, "history")
      return
    }
    if (!openExample.current) return
    openExample.current = false
    if (!docker && !live && page === undefined && !example.blank) void submitRef.current(false)
  }, [route, docker, page])

  const library = <Library
    open={route.group} setOpen={group => update({ group })}
    catalog={catalog} selected={selected} choose={choose} busy={busy}
    preview={selection => {
      setDrawer(undefined)
      setPreview({ symbol: "pipeline." + selection.scenario.pipeline, selection: selection.scenario === scenario ? undefined : selection })
    }}
    query={query} setQuery={setQuery} resource={resource} setResource={setResource}
    indexes={policies.indexes} driver={driver} setDriver={setDriver}
    filterOpen={filterOpen} setFilterOpen={setFilterOpen}
  />
  const historyLabel = t("Run history", "运行历史")
  const codeLabel = t("Get code", "获取代码")
  const canTour = domain.translations !== false && !docker && !customized && example.id === "low-debt-burden"
  const demo = pretty({ ...example.request, installment: 4000 })
  const guideLabel = t("Scenario guide", "场景指南")
  const tipStep = source === original ? 1 : source === demo && !stale && run?.record ? 3 : 2
  return <MenuContext.Provider value={{ menus: route.menus, change: patch => update({ menus: { ...route.menus, ...patch } }) }}>
  <PolicyContext.Provider value={{ index: previewDomain === domain ? displayed : policies.indexes[domain.id], open: showSource, manage: offline ? undefined : key => navigate(domain.id + "/" + key) }}>
    {renderHeader({ page, navigate, version: upgrade.version })}
    <div className="layout">
    {!offline && page !== undefined && <Suspense fallback={<Loading>{t("Loading resources…", "正在加载资源…")}</Loading>}>
      <ResourcesPage unavailable={policies.unavailable} catalog={catalog} indexes={policies.indexes} selected={selected} target={page || undefined}
        setTarget={page => update({ page })} filter={route.providerFilter} setFilter={providerFilter => update({ providerFilter, page: "" })}
        choose={selection => {
          navigate(); setQuery(""); setResource(""); setDriver(""); choose(selection)
          window.scrollTo(0, 0)
        }}
        open={(symbol, d) => {
          const scenario = d.groups.find(g => symbol === "pipeline." + g.pipeline) ?? d.groups[0]
          setPreview({ symbol, selection: { domain: d, scenario, example: scenario.examples[0] } })
        }}
        session={session} values={fixtures} busy={busy} refresh={policies.refresh}
        save={next => { saveFixtures(next); setRun(undefined) }}/>
    </Suspense>}
    {page === undefined && <>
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
      <div className="scenario-bar">
        {viewport < 1024 && <DesignIconButton label={t("Scenarios", "场景库")} aria-haspopup="dialog"
          onClick={() => setDrawer("library")}><Menu/></DesignIconButton>}
        <h2>{title(scenario)}</h2>
        <DesignIconButton label={guideLabel} aria-haspopup="dialog" onClick={() => setGuide(0)}>
          <BookOpen/>
        </DesignIconButton>
        <div className="tools playground-tools">
          <DesignIconButton label={historyLabel} disabled={busy} aria-haspopup="dialog"
            onClick={() => setDrawer("history")}><History/></DesignIconButton>
          {viewport < 640
            ? <DesignIconButton label={codeLabel} aria-haspopup="dialog" onClick={() => setGuide(1)}><FileCode/></DesignIconButton>
            : <DesignButton variant="ghost" aria-haspopup="dialog" onClick={() => setGuide(1)}><FileCode/>{codeLabel}</DesignButton>}
        </div>
      </div>
      {canTour && tips === "show" && (source === original || source === demo) && <div className="tour">
        <span className="tour-step">{tipStep}/3</span>
        <div aria-live="polite">
          <strong>{t("Try your first decision", "体验第一次决策")}</strong>
          <p>{tipStep === 1 ? t("Raise the monthly installment from 1,000 to 4,000. Will the loan still be approved?", "把月供从 1,000 提高到 4,000，贷款还能通过吗？")
            : tipStep === 2 ? t("Run the edited request and check how the debt ratio changes.", "运行修改后的请求，查看负债率变化。")
            : t("The debt ratio is now 60%. Open Trace to see why the loan was declined.", "负债率升至 60%。打开执行轨迹，查看拒绝原因。")}</p>
        </div>
        <DesignButton disabled={busy} onClick={() => {
          if (tipStep === 1) setSource(demo)
          else if (tipStep === 2) void submit(true)
          else {
            setTips("hide")
            setResultTab("trace")
            resultAnchor.current?.scrollIntoView({ block: "nearest" })
          }
        }}>{tipStep === 1 ? t("Set to 4,000", "设为 4,000") : tipStep === 2 ? t("Run this request", "运行此请求") : t("See why", "查看原因")}<ChevronRight size={14}/></DesignButton>
        <DesignIconButton label={t("Dismiss tips", "关闭引导")} onClick={() => setTips("hide")}><X size={16}/></DesignIconButton>
      </div>}
      {offline && <ProjectInfo catalog={catalog} selected={selected} run={run}/>}
      {offline && run?.error && example.evidence === "record" && !run.ignoreRecord && <div className="custom-notice">
        {t("The recording could not be used.", "当前记录无法用于本次请求。")}
        <DesignButton variant="ghost" disabled={busy} onClick={() => void submit(true, draft, true)}>
          {t("Run without the recording", "忽略记录离线试算")}
        </DesignButton>
      </div>}
      {storageError && <DesignAlert danger>{t("Tab storage is unavailable or full. Changes will be lost on refresh.", "标签页存储不可用或已满，刷新后会丢失修改。")}</DesignAlert>}
      {!showDocker && session.active && <SessionBar session={session} busy={busy}/>}
      {upgrade.dialog}
      {missing && <DesignAlert>
        {t("Live simulation requires Codel Full", "实时模拟需要 Codel 完整版")} · {missing}.
        {" "}{t("You can also replay this case without Docker.", "也可以直接回放，无需 Docker。")}
      </DesignAlert>}
      {showDocker && !missing && <DockerStatus scenario={scenario} progress={progress} run={run} session={session} busy={busy}/>}
      {replaying && run?.record && <div className="custom-notice" role="status">
        <History size={15}/>{run.evidence === "history" ? t("History replay", "历史回放") : run.evidence === "frozen" ? t("Frozen simulation", "冻结试算") : t("Recorded case", "用例回放")}
        {" · "}{t("Using recorded time and responses. No services contacted or actions sent.", "使用记录的时间和资源响应，未连接外部服务或投递动作。")}
      </div>}
      {draft && <div className="custom-notice">
        {t("Temporary policy", "临时策略")} · {Object.keys(draft).map(file =>
          <Source key={file} to={"file." + file}>{file}</Source>)}
        <DesignButton variant="ghost" disabled={busy} onClick={() => { saveCopies(old => ({ ...old, [domain.id]: undefined })); setRun(undefined) }}>{t("Restore original policy", "恢复原策略")}</DesignButton>
      </div>}
      {customized > 0 && <div className="custom-notice">
        <DesignButton variant="ghost" onClick={() => navigate("")}><Database size={14}/>{t("Custom test data", "自定义测试数据")} ({customized})</DesignButton>
        {running ? null : replaying ? t("Replay uses saved responses instead of current edits", "回放使用记录中的响应，忽略当前测试数据修改") : run?.record ? (run.usedFixtures?.length
          ? t("Used in this run · checks paused", "本次使用了自定义数据，暂停核对预期")
          : t("No edited rows read in this run", "本次未读取已修改的数据")) :
          t("Checks pause only for affected runs", "只对受影响的运行暂停核对预期")}
        <DesignButton variant="ghost" disabled={busy} onClick={() => { saveFixtures({}); setRun(undefined) }}>{t("Reset all", "全部重置")}</DesignButton>
      </div>}
      <div className="workspace">
        <section className="panel request" aria-busy={busy}>
          <div className="panel-title"><h2><Braces size={18}/>{t("Request", "构造请求")}</h2>
            <span className="expected">{example.expected ? <>{t("Expected", "预期")} <DesignBadge value={example.expected.outcome}/></> : t("No expectation", "未设预期")}</span>
          </div>
          {!example.blank && <div className="presets">
            <h3>{t("Test cases", "测试用例")} <small>{scenario.examples.length}</small><CaseCheck key={domain.id + "/" + scenario.pipeline} selected={selected} mode={mode} missing={missing} upgrade={upgrade.request} draft={draft} busy={busy} fixtures={fixtures} session={session}/></h3>
            <div className="chips">{scenario.examples.map(c => <button key={c.id} disabled={busy}
              aria-pressed={c === example} onClick={() => choose({ domain, scenario, example: c })}>
              {c === example && <Check size={14}/>}{name(c)}
            </button>)}</div>
            {offline && !live && scenario.stateful && <p>{t("Each run uses its own recorded state. Earlier requests are not re-executed.", "每次使用独立的状态观测，不重新执行前序请求。")}</p>}
            {!offline && !live && scenario.stateful && index > 0 && <p>{plural(index, "Replays 1 earlier step in fresh state.", `Replays ${index} earlier steps in fresh state.`, `在独立环境中先执行前 ${index} 步。`)}</p>}
          </div>}
          <div className="json-head">
            <h3>{t("Request body", "请求体")} <Source to={"file." + (domain.input ?? "input-schema.yaml")}><small>{t("Schema", "输入结构")}</small></Source></h3>
            <div className="tools">
              <DesignButton variant="ghost" disabled={busy || !!inputError} onClick={() => setSource(formatJson(source))}><CodeXml/>{t("Format", "格式化")}</DesignButton>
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
          {allowDelivery && <DesignButton variant="ghost" disabled={busy || !!inputError} onClick={() => void submit(true, draft, false, true)}>{t("Run and deliver…", "执行并投递…")}</DesignButton>}
          <div className="run-actions">
          <DesignButton variant="primary" onClick={() => void submit(true, draft, run?.ignoreRecord)} disabled={busy || !!inputError}>
            {busy ? <LoaderCircle className="spin" size={17}/> : <Play size={16} fill="currentColor"/>}
            {busy ? t("Running…", "运行中…") : missing ? t("Upgrade to run", "升级后运行") : live ? t("Run live", "实时执行") : docker ? t("Run with Docker", "用 Docker 运行") : offline ? t("Run simulation", "运行模拟") : t("Run locally", "本地运行")}
            {!busy && <kbd className="shortcut">{isMac ? "⌘↵" : "Ctrl+↵"}</kbd>}
          </DesignButton>
          {example.evidence === "record" && (!offline || live) &&
            <DesignButton disabled={busy || !!inputError} onClick={() => void submit(true, draft, false, false, "replay")}>
              <History size={15}/>{edited || draft ? t("Use recorded data", "用记录试算") : t("Replay case", "回放用例")}
            </DesignButton>}
          </div>
          {!offline && !docker && (scenario.kafka || !!run?.plan?.length) &&
            <DesignButton variant="ghost" className="delivery-test" disabled={busy || !!inputError}
              onClick={() => void submit(true, draft, false, false, "delivery")}>
              <Box size={15}/>{noKafka ? t("Upgrade to test delivery", "升级后测试投递") : t("Test delivery locally", "测试本地投递")}{scenario.kafka && " · Kafka (Docker)"}
            </DesignButton>}
          {!offline && noKafka && !missing && <DesignAlert>
            {t("Kafka delivery requires Codel Full. You can still run the decision and inspect its delivery plan.", "Kafka 投递需要 Codel 完整版。仍可实时决策并查看投递计划。")}
          </DesignAlert>}
        </section>
        <div className="result-slot" ref={resultAnchor}>
          <Result tab={resultTab} setTab={setResultTab} onWhatIf={() => setWhatIf(true)}
            key={scenario.pipeline} run={run} runs={history} busy={busy} progress={progress}
            stale={stale} restore={() => setSource(run!.source)}/>
        </div>
      </div>
      <footer><ShieldCheck size={15}/>{replaying ? t("Replay uses saved data and never sends actions.", "回放使用已保存的数据，不会投递动作。")
        : testingDelivery ? t("Test delivery uses only local HTTP and Kafka services.", "测试投递仅使用本机的 HTTP 和 Kafka 服务。")
        : live ? t("Live resources. Runs may update state. Delivery requires explicit confirmation.", "使用实际资源，运行可能更新状态。投递需要单独确认。") : offline ? t("Offline only. No policy files, state or external systems are changed.", "仅离线执行，不修改策略文件、状态或外部系统。") : docker && session.reuse ? t("Containers are shared in this tab. Each run starts with fresh policy state. Kafka deliveries stay local.", "容器在标签页内复用。每次运行使用独立的策略状态，Kafka 消息仅投递到本地。")
        : docker ? t("Temporary containers are removed after each run. Kafka messages stay in the local broker. HTTP actions use a local mock.", "每次运行后自动清理临时容器。Kafka 消息仅投递到本地代理，HTTP 动作使用本地模拟服务。")
        : t("Local simulation with synthetic data. Actions are returned without delivery.", "使用本地模拟数据运行，动作仅展示，不会发送。")}</footer>
    </main>
    </>}
    {page === undefined && guide !== undefined && <Suspense fallback={
      <DesignDialog title={guideLabel} close={() => setGuide(undefined)}><Loading>{t("Loading…", "正在加载…")}</Loading></DesignDialog>
    }>
      <PlaygroundGuide selection={selected} version={upgrade.version} run={run} stale={stale || busy} close={() => setGuide(undefined)}
        tab={guide} change={tab => update({ guide: tab })} runtime={route.runtime} setRuntime={runtime => update({ runtime })}
        canTour={canTour && (source === original || source === demo)}
        tour={() => { setTips("show"); setGuide(undefined) }}/>
    </Suspense>}
    {page === undefined && whatIf && run?.record && <DesignDialog className="debug-dialog"
      title={t("What-if", "假设分析") + " · " + name(run.example)} close={() => setWhatIf(false)}>
      <div className="debug-body">
        <Suspense fallback={
          <Loading>{t("Loading analysis…", "正在加载分析…")}</Loading>
        }>
          <WhatIf replayOnly={!!missing} session={session} run={run} apply={text => {
            if (stale) return setReplacement(text)
            setSource(text)
            setWhatIf(false)
          }}/>
        </Suspense>
      </div>
    </DesignDialog>}
    {replacement && <DesignDialog confirm className="confirm" close={() => setReplacement(undefined)}
      title={t("Replace your draft?", "覆盖当前草稿？")}>
      <p>{t("The preview is based on your last run. Applying it will replace your unrun changes.",
        "预览基于上次运行的请求。应用预览会覆盖尚未运行的修改。")}</p>
      <div className="tools">
        <DesignButton onClick={() => setReplacement(undefined)}>{t("Cancel", "取消")}</DesignButton>
        <DesignButton variant="primary" onClick={() => {
          setSource(replacement); setReplacement(undefined); setWhatIf(false)
        }}>{t("Replace draft", "覆盖草稿")}</DesignButton>
      </div>
    </DesignDialog>}
    {drawer && <DesignDialog className={drawer === "library" ? "library-dialog" : "history-dialog"} close={() => setDrawer(undefined)} title={drawer === "library" ? t("Scenarios", "场景库") : `${historyLabel} (${history.length})`}>
      {drawer === "library" ? library :
        <div className="records">
          {!offline && <div className="tab-restore">
            <DesignSelect compact label={t("On refresh", "刷新时")} value={remember ? "keep" : "clear"}
              options={[["clear", t("Clear on refresh", "刷新后清空")], ["keep", t("Keep in this tab", "当前标签页保留")]]}
              onChange={value => {
                if (value === "clear") setStorageError(!saveTab())
                keep(value === "keep")
              }}/>
            <p>{t("Keep the request, test data and recent runs through a reload. Closing the tab ends storage. Docker sessions always close on reload.",
              "开启后刷新可恢复请求、测试数据和最近运行。关闭标签页即清空。刷新仍会结束 Docker 会话。")}</p>
          </div>}
          {history.map(item => {
            const itemEdited = isEdited(item.source, item.example.request)
            const elapsed = item.record?.profile.events.find(e => e.kind === "decision")?.elapsed_us
            const subject = item.record?.facts.subject ?? item.record?.facts.operation
            const mismatch = item.checks.some(c => c.passed === false)
            return <div className="history-row" key={item.id}><button aria-current={item.id === run?.id ? "true" : undefined}
              onClick={() => choose(item, item)}>
              <span>
                {title(item.scenario)} · {name(item.example)}
                <small className="record-meta">
                  {item.time} · {item.replay || item.evidence === "replay" || item.evidence === "frozen" ? t("Replay", "回放") : item.deliveryTest ? t("Test delivery", "测试投递") : item.mode === "docker" ? "Docker" : t("Local", "本地")}
                  {typeof subject === "string" && " · " + subject}
                  {elapsed != null && " · " + (elapsed / 1000).toFixed(2) + " ms"}
                  {!!item.usedFixtures?.length && ` · ${t("Custom data", "自定义数据")}`}
                  {itemEdited && ` · ${t("Edited", "已修改")}`}
                  {mismatch && ` · ${t("Mismatch", "与预期不符")}`}
                </small>
              </span>
              {item.record ? <DesignBadge value={item.record.result.Ok.outcome}/> : <span className="error">{t("Error", "错误")}</span>}
            </button>
              {item.record && item.runId && <DesignButton variant="ghost" disabled={busy} onClick={() => {
                choose(item, item)
                pendingReplay.current = item
              }}><History size={14}/>{t("Replay", "回放")}</DesignButton>}
            </div>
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
        <DesignButton variant="danger" onClick={() => { setHistory([]); setConfirmClear(false); update({ drawer: undefined, runId: undefined, menus: {} }) }}>
          {t("Clear history", "清空历史")}
        </DesignButton>
      </div>
    </DesignDialog>}
    {preview && <Suspense fallback={<span role="status">{t("Opening policy…", "正在打开策略…")}</span>}>
      <PolicyContext.Provider value={{ index: displayed, open: showSource }}>
      <PolicyDrawer preview={preview} change={patch => setPreview({ ...preview, ...patch })} domain={previewDomain} failed={policies.failed} refresh={policies.refresh}
        dirty={source !== original || Object.values(copies).some(Boolean)} original={policies.index}
        tryDraft={preview.selection || page !== undefined || whatIf || guide !== undefined || (preview.run && preview.run !== run)
          ? undefined : (file, value) => {
            const changes = { ...draft, [file]: value }
            if (value === policies.index?.files.get(file)?.source) delete changes[file]
            showSource(undefined)
            void submit(true, Object.keys(changes).length ? changes : {}, false, false, replaying && run?.runId ? "frozen" : undefined)
          }}
        busy={busy || !!inputError} run={preview.run ?? (stale || preview.selection ? undefined : run)}
        source={preview.selection ? preview.selection.example.source ?? pretty(preview.selection.example.request) : preview.run?.source ?? source}
        close={() => showSource(undefined)}
        choose={target => {
          showSource(undefined)
          setWhatIf(false)
          setGuide(undefined)
          navigate()
          if (target !== scenario) {
            setQuery(""); setResource(""); setDriver("")
            choose({ domain: previewDomain, scenario: target, example: preview.selection?.scenario === target ? preview.selection.example : target.examples[0] })
          }
        }}/>
      </PolicyContext.Provider>
    </Suspense>}
    </div>
  </PolicyContext.Provider>
  </MenuContext.Provider>
}

function App() {
  const [lang, setLang] = useDisplayPreference("lang", "codel.language", "en-US", ["en-US", "zh-CN"])
  return <Language.Provider value={lang}><TooltipProvider delayDuration={300}>
    <Workspace lang={lang} setLang={setLang}/>
  </TooltipProvider></Language.Provider>
}

function Workspace({ lang, setLang }: { lang: string; setLang: (lang: string) => void }) {
  const [theme, setTheme] = useTheme()
  const { t } = useLabels()
  const [catalog, setCatalog] = useState<Catalog>()
  const [failed, setFailed] = useState(false)
  const resources = t("Resources", "资源管理")
  const ThemeIcon = theme === "system" ? Monitor : theme === "dark" ? Moon : Sun
  useLayoutEffect(() => {
    document.documentElement.lang = lang
  }, [lang])
  useEffect(() => {
    api("/api/v1/project").then(r => { if (!r.ok) throw Error(); return r.json() })
      .then(setCatalog).catch(() => setFailed(true))
  }, [])
  const renderHeader = ({ page, navigate, version }: HeaderProps) => (
    <header>
      <a href="https://github.com/corintai/Codel" target="_blank" rel="noopener noreferrer"
        aria-label={t("Codel on GitHub (opens in a new tab)", "Codel GitHub 项目主页（在新标签页打开）")}>
        <img src={logo} alt="Codel" width="96" height="32"/>
      </a>
      <h1 className="visually-hidden">{page === undefined ? "Codel Playground" : resources + " · Codel Playground"}</h1>
      <nav className="page-nav" aria-label={t("Main navigation", "主导航")}>
        <button aria-label="Codel Playground" aria-current={page === undefined ? "page" : undefined} disabled={!catalog} onClick={() => navigate(undefined)}>Playground</button>
        {!offline && <button aria-current={page !== undefined ? "page" : undefined} disabled={!catalog} onClick={() => navigate("")}>{resources}</button>}
      </nav>
      {catalog && <code>{version ?? catalog.version}</code>}
      <DesignSelect compact icon={<ThemeIcon size={16}/>} label={t("Theme", "主题")} value={theme} onChange={setTheme}
        options={[["system", t("System", "跟随系统")], ["light", t("Light", "浅色")], ["dark", t("Dark", "深色")]]}/>
      <DesignSelect compact icon={<Globe size={16}/>} label={t("Language", "语言")} value={lang} onChange={setLang}
        options={[["en-US", "English"], ["zh-CN", "简体中文"]]}/>
    </header>
  )
  if (catalog) return <Playground catalog={catalog} renderHeader={renderHeader}/>
  return <>
    {renderHeader({ navigate: () => {} })}
    {failed ?
      <div className="empty" role="alert"><DesignButton onClick={() => location.reload()}>{offline ? t("Open the launch URL from your terminal", "请打开终端中打印的完整启动链接") : t("Cannot load scenarios. Retry", "场景加载失败，点击重试")}</DesignButton></div>
      : <Loading>{t("Loading scenarios…", "正在加载场景…")}</Loading>}
  </>
}
createRoot(document.getElementById("root")!).render(<App/>)
