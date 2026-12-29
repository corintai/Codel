import { api } from "./api"
import { useEffect, useRef, useState } from "react"
import { ArrowRight, Database, Server } from "lucide-react"
import { DesignAlert, DesignButton, DesignSelect, Loading } from "./components/design"
import { DesignInput, DesignSearchInput } from "./components/DesignInput"
import { JsonBlock } from "./components/JsonView"
import { PolicyContext, Source } from "./links"
import { pretty, useLabels, type Catalog, type Domain, type Overrides, type Selection } from "./model"
import type { PolicyIndex } from "./policyIndex"
import { SessionBar, type Session } from "./session"

function FixtureEditor({ catalog, driver, keys, values, save, busy }: {
  catalog: Catalog; driver: string; busy: boolean; keys: string[]; values: Overrides; save: (next: Overrides) => void
}) {
  const { t } = useLabels()
  const fields = Object.entries(catalog.fields).filter(([, field]) => field.driver === driver &&
    (driver === "sqlite" ? keys.includes(field.metric.split(".")[0])
      : driver === "http" ? field.metric === "fault" || keys.includes("borrower_records")
      : driver !== "neo4j" || keys.includes(field.key)))
  const [saved, setSaved] = useState(false)
  const [draft, edit] = useState<Record<string, string>>({})
  if (!fields.length) return null
  const changed = fields.some(([id]) => id in values)
  const next = { ...values }
  let valid = true
  for (const [id, field] of fields) {
    const raw = draft[id] ?? String(values[id] ?? field.value)
    if (!/^\d+$/.test(raw) || Number(raw) > field.max) valid = false
    if (Number(raw) === field.value) delete next[id]
    else next[id] = Number(raw)
  }
  return <form className="panel resource-section" onSubmit={e => {
    e.preventDefault()
    if (valid && !busy) { save(next); edit({}); setSaved(true) }
  }}>
    <h2>{t("Test data", "测试数据")}{changed && <small>{t("Modified", "已修改")}</small>}</h2>
    <p>{t("Saved values apply to subsequent runs in this tab. Changes to a database may restart its container.",
      "保存后对当前标签页后续运行生效。修改数据库测试数据可能重启对应容器。")}</p>
    {driver === "http" && <p>{t("These settings apply to all local HTTP mocks. Action failures apply only to test deliveries.", "此设置应用于全部本地 HTTP 模拟服务，动作故障仅对测试投递生效。")}</p>}
    {driver === "redis" && <p>{t("Set empty to 1 to simulate missing keys.", "将 empty 设为 1 可模拟键缺失。")}</p>}
    {driver === "neo4j" && <p>{t("Use 0 to remove all relationships for a graph, 1 to restore them.", "0 表示移除该图的所有关系，1 表示恢复。")}</p>}
    {fields.map(([id, field]) => <label className="fixture" key={id}>
      <span><small>{field.metric}</small><code>{field.key}</code></span>
      <small>{t("Default", "默认")} {field.value}</small>
      {id === "http.fault.mode" ? <DesignSelect label={t("All loopback HTTP providers", "所有本地 HTTP 服务")}
        value={draft[id] ?? String(values[id] ?? 0)} onChange={v => { edit({ ...draft, [id]: v }); setSaved(false) }}
        options={[["0", t("Normal", "正常")], ["1", "HTTP 503"], ["2", t("Timeout", "超时")],
          ["3", t("Bad model output", "模型响应异常")], ["4", t("Action 503", "动作投递 503")]]}/> :
      <DesignInput type="number" required min={0} max={field.max} step={1} aria-label={field.metric + " " + field.key}
        value={draft[id] ?? values[id] ?? field.value} onChange={e => { setSaved(false); edit({ ...draft, [id]: e.target.value }) }}/>}
    </label>)}
    {!valid && <DesignAlert danger>{t("Enter a whole number in the allowed range.", "请输入范围内的整数。")}</DesignAlert>}
    <div className="tools">
      <DesignButton type="submit" disabled={busy || !valid || !Object.keys(draft).length} variant="primary">{t("Save test data", "保存测试数据")}</DesignButton>
      <DesignButton disabled={busy || (!changed && !Object.keys(draft).length)} onClick={() => {
        const reset = { ...values }
        fields.forEach(([id]) => delete reset[id])
        edit({}); save(reset); setSaved(false)
      }}>{t("Reset defaults", "恢复默认值")}</DesignButton>
      {saved && <small role="status">{t("Saved for the next run", "已保存，下次运行生效")}</small>}
    </div>
  </form>
}

export default function ResourcesPage({ catalog, unavailable, indexes, selected, target, setTarget, filter, setFilter, choose, open, session, values, save, busy, refresh }: {
  catalog: Catalog; unavailable: Domain[]; indexes: Record<string, PolicyIndex>; selected: Selection
  target?: string; setTarget: (key: string) => void; filter: string; setFilter: (driver: string) => void
  choose: (value: Selection) => void; open: (symbol: string, domain: Domain) => void
  session: Session; values: Overrides; save: (values: Overrides) => void; busy: boolean; refresh: () => void
}) {
  const { t, domainName, title, label, name } = useLabels()
  const [query, setQuery] = useState("")
  const [samples, setSamples] = useState<Record<string, unknown[]>>({})
  const [samplesFailed, setSamplesFailed] = useState(false)
  const [attempt, retry] = useState(0)
  const defaultKey = selected.domain.id + "/" +
    indexes[selected.domain.id]?.dependencies(selected.scenario.pipeline).find(d => d.provider)?.provider
  useEffect(() => {
    const abort = new AbortController()
    setSamplesFailed(false)
    api("/api/v1/samples", { signal: abort.signal })
      .then(r => { if (!r.ok) throw Error(); return r.json() })
      .then(setSamples).catch(() => { if (!abort.signal.aborted) setSamplesFailed(true) })
    return () => abort.abort()
  }, [attempt])
  const providers = catalog.domains.flatMap(domain => {
    const index = indexes[domain.id]
    if (!index) return []
    return Array.from(index.drivers, ([provider, driver]) => ({
      domain, index, provider, driver, key: domain.id + "/" + provider,
      resources: Array.from(index.providers).filter(([, list]) => list.includes(provider)).map(([id]) => id),
    }))
  })
  const visible = providers.filter(p => (!filter || filter === p.driver) &&
    [domainName(p.domain), p.key, label(p.driver), ...p.resources].join(" ").toLowerCase().includes(query.trim().toLowerCase()))
  const requestedDomain = target?.split("/")[0] ?? selected.domain.id
  const pending = !indexes[requestedDomain] && !unavailable.some(d => d.id === requestedDomain)
  const active = visible.find(p => p.key === (target ?? defaultKey)) ?? (pending ? undefined : visible[0])
  const list = useRef<HTMLDivElement>(null)
  useEffect(() => {
    const item = list.current?.querySelector<HTMLButtonElement>("[aria-pressed=true]")
    if (!item || !list.current) return
    const outer = list.current.getBoundingClientRect()
    const inner = item.getBoundingClientRect()
    if (inner.top < outer.top || inner.bottom > outer.bottom)
      list.current.scrollTop += inner.top - outer.top - outer.height / 2
  }, [active?.key, providers.length])
  const drivers = [...new Set(providers.map(p => p.driver))].sort()
  function detail({ domain, provider, index, driver, resources, key }: typeof providers[number]) {
    const service = session.services.find(s => s.service === driver)
    const local = ["http", "memory", "sqlite"].includes(driver)
    const scenarios = domain.groups.filter(g => index.dependencies(g.pipeline).some(d => d.provider === provider))
    const keys = resources.map(id => index.tables.get(id) ?? id.split(".")[1])
    return <PolicyContext.Provider value={{ index, open: symbol => open(symbol, domain) }}>
      <div className="resource-detail" key={key}>
        <div>
          <small>{domainName(domain)} / {label(driver)}</small>
          <h2><Source to={provider}>{provider.slice(9)}</Source></h2>
          <p>{service ? t("Running in this session", "会话中运行") + " · " + service.host :
            local ? t("Local fixture · initialized per run", "本地模拟资源 · 每次运行初始化") :
            t("Docker · starts on demand", "Docker · 按需启动")}</p>
        </div>
        <section className="panel resource-section">
          <h2>{t("Bindings and schemas", "资源绑定与结构")}</h2>
          {samplesFailed && driver === "sqlite" && <DesignAlert danger>
            {t("Could not load the original sample rows.", "无法加载原始示例数据。")}
            <DesignButton onClick={() => retry(n => n + 1)}>{t("Retry", "重试")}</DesignButton>
          </DesignAlert>}
          {resources.map((id, i) => <div className="binding-row" key={id}>
            <div className="tools"><Source to={"binding." + id}><code>{id}</code></Source>
              {index.symbols.has(id) && <Source to={id}>{t("Catalog", "资源目录")}</Source>}</div>
            {index.schemas.has(id) && <details><summary>{t("Schema", "结构")}</summary>
              <JsonBlock compact source={pretty(index.schemas.get(id))} label={t("Schema", "结构") + " · " + id}/></details>}
            {driver === "sqlite" && samples[keys[i]] && <details><summary>{t("Original rows", "原始数据")} · {keys[i]}</summary>
              <JsonBlock compact source={pretty(samples[keys[i]])} label={t("Original rows", "原始数据") + " · " + keys[i]}/></details>}
          </div>)}
        </section>
        <FixtureEditor busy={busy} catalog={catalog} driver={driver} values={values} save={save} keys={keys}/>
        <section className="panel resource-section">
          <h2>{t("Related scenarios", "关联场景")} <small>{scenarios.length}</small></h2>
          {scenarios.map(scenario => <div key={scenario.pipeline}>
            <Source to={"pipeline." + scenario.pipeline}>{title(scenario)}</Source>
            <div className="chips">{scenario.examples.map(example =>
              <button key={example.id} disabled={busy} onClick={() => choose({ domain, scenario, example })}>
                {name(example)}<ArrowRight size={13}/>
              </button>)}</div>
          </div>)}
          {!scenarios.length && <p>{t("No linked scenario in this inventory.", "当前场景库中没有关联场景。")}</p>}
        </section>
      </div>
    </PolicyContext.Provider>
  }
  return <main className="resources-page">
    <div className="heading"><h2><Database size={20}/>{t("Resources", "资源管理")}</h2>
      <SessionBar session={session} busy={busy}/>
    </div>
    {!!unavailable.length && <DesignAlert danger>
      {t(`Could not load provider bindings for ${unavailable.map(domainName).join(", ")}.`,
        `${unavailable.map(domainName).join("、")}的提供方绑定加载失败。`)}
      <DesignButton onClick={refresh}>{t("Reload bindings", "重新加载绑定")}</DesignButton>
    </DesignAlert>}
    <div className="resource-grid">
      <section className="provider-list panel">
        <h2><Server size={17}/>{t("Providers", "提供方")} <small>{visible.length} / {providers.length}</small></h2>
        <DesignSearchInput value={query} onChange={e => setQuery(e.target.value)}
          aria-label={t("Search providers", "搜索提供方")} placeholder={t("Provider, resource or domain", "提供方、资源或领域")}/>
        <DesignSelect label={t("Driver", "驱动")} value={filter} onChange={setFilter}
          options={[["", t("All drivers", "全部驱动")], ...drivers.map(d => [d, label(d)] as [string,string])]}/>
        <div className="providers" ref={list}>
          {visible.map(p => <button key={p.key} onClick={() => setTarget(p.key)} aria-pressed={active === p}>
            <code>{p.provider.slice(9)}</code>
            <small>{domainName(p.domain)} · {label(p.driver)} {session.services.some(s => s.service === p.driver) && t("· Running", "· 运行中")}</small>
          </button>)}
        </div>
      </section>
      {active ? detail(active) : pending || (!providers.length && unavailable.length < catalog.domains.length)
        ? <Loading>{t("Loading providers…", "正在加载提供方…")}</Loading>
        : <p>{t("No matching providers.", "没有匹配的提供方。")}</p>}
    </div>
  </main>
}
