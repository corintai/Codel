import { offline, post } from "./api"
import { useEffect, useState } from "react"
import { ArrowRight, BookOpen, Check, Copy, Download, LoaderCircle } from "lucide-react"
import { DesignAlert, DesignBadge, DesignButton, DesignDialog, DesignTabs } from "./components/design"
import { Source } from "./links"
import { isEdited } from "./request"
import { useLabels, type Run, type Selection } from "./model"
import { Reference } from "./reference"
import { scenarioNotes } from "./scenarioNotes"
import shell from "../example/replay.sh?raw"
import python from "../example/replay.py?raw"
import typescript from "../example/replay.ts?raw"

function cliInstall(version: string) {
  const release = /^codel-cli (\d+\.\d+\.\d+)$/.exec(version)?.[1]
  if (!release) return
  return `curl -fsSL https://corint.ai/codel/install | bash -s -- --version ${release}
export PATH="$HOME/.corint/bin:$PATH"
codel --version`
}

function CodeBlock({ text }: { text: string }) {
  const { t } = useLabels()
  const [copied, set] = useState<boolean>()
  useEffect(() => {
    if (copied === undefined) return
    const timer = setTimeout(() => set(undefined), 1800)
    return () => clearTimeout(timer)
  }, [copied])
  async function copy() {
    try { await navigator.clipboard.writeText(text.trim()); set(true) }
    catch { set(false) }
  }
  return <div className="snippet">
    <DesignButton variant="ghost" onClick={copy}>
      {copied ? <Check size={14}/> : <Copy size={14}/>}
      {copied ? t("Copied", "已复制") : copied === false ? t("Copy failed", "复制失败") : t("Copy", "复制")}
    </DesignButton>
    <pre>{text.trim()}</pre>
  </div>
}

function CodeExamples({ version, run, stale, selected, set }: {
  version: string; run?: Run; stale: boolean; selected: number; set: (value: number) => void
}) {
  const { t, name } = useLabels()
  const [busy, wait] = useState(false)
  const [error, fail] = useState<number | "catalog">()
  const languages = [
    ["CLI", cliInstall(version), shell],
    ["Python", "python3 -m pip install corint-codel", python],
    ["TypeScript", "npm install @corint/codel tsx", typescript],
  ] as const
  const [, install, code] = languages[selected]
  async function download(item: Run) {
    wait(true)
    fail(undefined)
    try {
      const response = offline ? await post("export", { runId: item.runId }) : await fetch("/api/project", {
        method: "POST", headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ mode: item.mode, case: item.example.id, domain: item.domain.id,
          pipeline: item.scenario.pipeline, record: item.recordJson, draft: item.draft, source: item.source }),
      })
      if (!response.ok) {
        const body = await response.json().catch(() => null)
        fail(body?.error === "catalog" ? "catalog" : response.status)
        return
      }
      const link = document.createElement("a")
      link.download = `codel-${item.example.id}.zip`
      link.href = URL.createObjectURL(await response.blob())
      link.click()
      setTimeout(() => URL.revokeObjectURL(link.href), 1000)
    } catch { fail(0) }
    finally { wait(false) }
  }
  if (offline) return <div className="guide-content">
    <h3>{t("Offline replay", "离线回放")}</h3>
    <p>{t("The ZIP includes the exact policy, input and recorded responses. It may contain sensitive information.",
      "压缩包包含本次运行的策略、输入和资源响应，可能含有敏感信息。")}</p>
    <DesignButton variant="primary" disabled={!run?.runId || busy || stale || !run.record} onClick={() => run && void download(run)}>
      <Download size={16}/>{t("Download project", "下载项目")}
    </DesignButton>
    {error != null && <DesignAlert danger>{t("Export failed. Run again and retry.", "导出失败，请重新运行后再试。")}</DesignAlert>}
    <p>{t("Extract the ZIP, then run this command in the extracted directory.", "解压后进入项目目录，运行以下命令。")}</p>
    <CodeBlock text="sh replay.sh"/>
    <p>{t("Open Compare to export a regression test or draft patch.", "在对比页可导出回归测试或草稿补丁。")}</p>
  </div>
  return <div className="guide-content">
    <h3>{t("1. Download and unzip the example", "1. 下载并解压示例")}</h3>
    <p>{t("The ZIP includes the policy, your request, recorded responses and three runnable examples. Replay uses local files and never sends actions.",
      "压缩包包含策略、请求、资源响应和三种可运行示例。回放只读取本地文件，不会发送动作。")}</p>
    <p>{t("The request and internal reasons may be sensitive. Use Import in Decision Studio to check the ZIP offline.",
      "请求和内部决策原因可能含有敏感信息。可在 Decision Studio 中导入 ZIP 并离线验证。")}</p>
    <div className="guide-export">
      <DesignButton variant="primary" disabled={!run?.recordJson || busy || stale} onClick={() => run && void download(run)}>
        {busy ? <LoaderCircle className="spin" size={16}/> : <Download size={16}/>}{t("Download project", "下载示例项目")}
      </DesignButton>
      {run?.record && !stale ? <><span>{name(run.example)}{isEdited(run.source, run.example.request) && t(" (edited)", "（已修改）")}</span><DesignBadge value={run.record.result.Ok.outcome}/></> :
        <small>{t("Run the current request to enable export.", "请先成功运行当前请求，再导出示例。")}</small>}
    </div>
    {error != null && <DesignAlert danger>{error === 409 ? t("Replay did not match. Run the case again and retry.", "回放不匹配，请重新运行用例后重试。")
      : error === "catalog" ? t("Could not build the offline catalog. Check the example bindings.", "离线资源目录生成失败，请检查示例绑定。")
      : error === 413 ? t("The record exceeds the export size limit.", "执行记录超过导出大小限制。") :
        t("Could not build the project. Check the local server and retry.", "生成项目失败，请检查本地服务后重试。")}</DesignAlert>}
    <h3>{t("2. Choose a runtime", "2. 选择运行方式")}</h3>
    <div className="chips">{languages.map(([id], i) => <button key={id} aria-pressed={selected === i}
      onClick={() => set(i)}>{id}</button>)}</div>
    {install ? <>
      <p>{selected === 0
        ? t("For a development build, use the CLI that started Playground. For a published release, use Bash on macOS or Linux (glibc).", "开发版本请使用启动 Playground 的 CLI。正式发布后可在 macOS 或 Linux（glibc）上用 Bash 安装。")
        : t("Install once if needed. For an existing installation, match the version in version.txt.", "按需安装一次。已安装时，请检查版本与 version.txt 一致。")}</p>
      <CodeBlock key={install} text={install}/>
    </> : <p>{t("The installer requires a stable release. Use the CLI build listed in version.txt.", "安装脚本仅支持正式版。请使用 version.txt 中列出的 CLI 构建版本。")}</p>}
    <h3>{t("3. Replay from the extracted folder", "3. 在解压目录中回放")}</h3>
    <CodeBlock key={selected} text={code}/>
    {selected > 0 && <p>{t("Run the included file with", "运行压缩包内的示例文件")} <code>{selected === 1 ? "python3 replay.py" : "npx tsx replay.ts"}</code></p>}
  </div>
}

export default function PlaygroundGuide({ selection, version, run, stale, close, tab, change, runtime, setRuntime, tour, canTour }: {
  selection: Selection; version: string; run?: Run; stale: boolean; close: () => void; tab: number
  change: (tab: number) => void; runtime: number; setRuntime: (runtime: number) => void
  tour: () => void; canTour: boolean
}) {
  const { t, title, hint, name, label, domainName } = useLabels()
  const { scenario, example } = selection
  const notes = selection.domain.translations === false ? undefined : scenarioNotes[scenario.pipeline]
  const topics = new Set(["pipeline", "expression", ...scenario.resources, "registry", "contracts"])
  if (scenario.containers.includes("neo4j")) topics.add("graph")
  const syntax: Record<string, [string, string]> = {
    pipeline: ["Step order, branching and decision rows", "步骤顺序、分支与决策行"],
    registry: ["Select a pipeline for a request", "按请求选择决策流程"],
    expression: ["Compare values and combine conditions", "数值比较与条件组合"],
    contracts: ["Match resources to their contracts", "资源与契约的匹配"],
    feature: ["Lookups, aggregates and time windows", "查询、聚合与时间窗口"],
    rule: ["Conditions and rule results", "条件与规则结果"],
    ruleset: ["Combine multiple rules", "组合多条规则"],
    table: ["Choose a matching row", "选择匹配行"],
    state: ["Read and commit state", "读取和提交状态"],
    service: ["Call a service operation", "调用服务操作"],
    model: ["Use model inference", "使用模型推理"],
    graph: ["Traverse relationships", "查询关联关系"],
    list: ["Check list membership", "检查名单成员"],
    action: ["Describe requested actions", "声明请求的动作"],
  }
  return <DesignDialog title={title(scenario)} close={close} className="play-guide">
    <DesignTabs id="guide" value={tab} change={change} label={t("Playground guide", "Playground 指南")}
      tabs={[[t("Scenario guide", "场景指南")], [t("Code examples", "代码示例")], [t("Language reference", "语法文档")]]}/>
    <div className="guide-scroll" role="tabpanel" id="guide-panel" aria-labelledby={`guide-tab-${tab}`} key={tab}>
      {tab === 0 && <div className="guide-content">
        {hint(scenario) && <><h3>{t("What to try", "试验方法")}</h3><p>{hint(scenario)}</p></>}
        {notes && <><h3>{t("How the policy works", "策略设计思路")}</h3><p>{t(...notes)}</p></>}
        <div className="guide-sources">
          <Source to="file.registry.yaml">{domainName(selection.domain)} · <code>{selection.domain.entry ?? "registry.yaml"}</code></Source>
          <Source to={"pipeline." + scenario.pipeline}><code>{scenario.source}</code></Source>
        </div>
        <h3>{t("Expected results with original inputs", "原始输入的预期结果")}</h3>
        <div className="guide-cases">{scenario.examples.map(c => <div key={c.id} aria-current={example === c}>
          <span>{name(c)}</span>{c.expected && <DesignBadge value={c.expected.outcome}/>}
        </div>)}</div>
        <p>{t("After a run, open Trace to follow the steps and inspect each comparison. Use What-if to change one input.",
          "运行后，打开执行轨迹查看每一步和条件比较结果。用假设分析调整输入。")}</p>
        <p>{t("The request and internal reasons may be sensitive. Use Import in Decision Studio to check the ZIP offline.",
      "请求和内部决策原因可能含有敏感信息。可在 Decision Studio 中导入 ZIP 并离线验证。")}</p>
    <div className="guide-export">
          <DesignButton onClick={() => change(1)}>{t("Get the code", "获取代码")}<ArrowRight size={15}/></DesignButton>
          {canTour && <DesignButton variant="ghost" onClick={tour}><BookOpen size={15}/>{t("Show first-run tips", "显示新手引导")}</DesignButton>}
        </div>
      </div>}
      {tab === 1 && <CodeExamples selected={runtime} set={setRuntime} version={version} run={run} stale={stale}/>}
      {tab === 2 && <div className="guide-content">
        <p>{t("Open the Codel 0.1 specification on GitHub. The policy drawer also links each file to its syntax.",
          "在 GitHub 打开 Codel 0.1 规范。策略抽屉中也可以从当前文件跳转到相关语法。")}</p>
        {Array.from(topics).filter(topic => syntax[topic]).map(topic =>
          <div className="guide-ref" key={topic}><Reference topic={topic}>
            {topic === "expression" ? t("Expressions", "表达式") : topic === "contracts" ? t("Contracts", "契约") : label(topic)}
          </Reference><span>{t(...syntax[topic])}</span></div>)}
        <p>{t("For the offline specification, run", "查看离线规范请运行")} <code>codel spec</code></p>
      </div>}
    </div>
  </DesignDialog>
}
