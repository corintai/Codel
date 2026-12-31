import { useEffect, useState } from "react"
import { api } from "./api"
import { DesignButton } from "./components/design"
import { Box, CheckCircle2, LoaderCircle, RefreshCw, TriangleAlert } from "lucide-react"
import { pretty, useLabels, type DockerSetup, type Progress, type Run, type Scenario, type Service } from "./model"
import { SessionBar, type Session } from "./session"
import { CopyJson, JsonBlock } from "./components/JsonView"
import { Source } from "./links"

export async function readJob(response: Response, update: (progress: Progress) => void) {
  const reader = response.body!.pipeThrough(new TextDecoderStream()).getReader()
  let pending = ""
  let progress: Progress = { services: [] }
  while (true) {
    const { value, done } = await reader.read()
    if (done) throw Error("Incomplete Docker run")
    const lines = (pending + value).split("\n")
    pending = lines.pop()!
    for (const line of lines) {
      const event = JSON.parse(line)
      if (event.result) return { ...event.result, progress }
      if (event.service) {
        const services = [...progress.services]
        const index = services.findIndex(s => s.service === event.service)
        const previous = services[index]
        const timeline = previous?.state === "pulling" && event.state === "pulling"
          ? previous.timeline
          : [...(previous?.timeline ?? []), { state: event.state, elapsed: event.elapsed }]
        const item = { ...previous, download: undefined, ...event, timeline }
        if (index < 0) services.push(item)
        else services[index] = item
        progress = { services }
      } else progress = { ...progress, phase: event.phase }
      update(progress)
    }
  }
}

export function SetupInstructions({ issue }: { issue: DockerSetup }) {
  const { t } = useLabels()
  const titles = {
    "colima-docker": t("Install Colima and the Docker CLI first", "请先安装 Colima 和 Docker CLI"),
    colima: t("Install Colima to run containers", "请先安装 Colima 以运行容器"),
    "docker-cli": t("Install the Docker CLI first", "请先安装 Docker CLI"),
    docker: t("Install the Docker CLI and start a local Docker engine", "请先安装 Docker CLI 并启动本机 Docker 引擎"),
    "start-docker": t("Start your local Docker engine", "请先启动本机 Docker 引擎"),
  }
  const command = {
    "colima-docker": "brew install colima docker", colima: "brew install colima", "docker-cli": "brew install docker",
    docker: "", "start-docker": "",
  }[issue]
  return <div className="setup-instructions">
    <strong>{titles[issue]}</strong>
    {command && <div className="setup-command">
      <code>{command}</code>
      <CopyJson read={() => command} label={t("Copy install command", "复制安装命令")}/>
    </div>}
    {issue === "colima" || issue === "colima-docker" ?
      <p>{t("Playground starts Colima on your next run. If you already have Docker Desktop, open it instead.",
        "安装后再次运行，Playground 会自动启动 Colima。若已有 Docker Desktop，直接启动它即可。")}</p>
      : issue === "docker-cli" && <p>{t("Make sure docker is on the Playground server’s PATH.", "请确保启动 Playground 的终端能找到 docker 命令。")}</p>}
  </div>
}

function SetupNotice({ run }: { run?: Run }) {
  const { t } = useLabels()
  const [issue, setIssue] = useState<DockerSetup | null>()
  const [revision, refresh] = useState(0)
  useEffect(() => {
    const controller = new AbortController()
    const recheck = () => refresh(n => n + 1)
    window.addEventListener("focus", recheck)
    api("/api/v1/container-setup", { signal: controller.signal })
      .then(response => response.ok ? response.json() : undefined)
      .then(data => { if (data && !controller.signal.aborted) setIssue(data.issue) })
      .catch(() => { /* The actual run still reports engine failures. */ })
    return () => {
      controller.abort()
      window.removeEventListener("focus", recheck)
    }
  }, [revision, run])
  if (!issue) return null
  return <div className="alert setup-notice" data-tone="warning" role="alert">
    <TriangleAlert size={18} aria-hidden="true"/>
    <div>
      <SetupInstructions issue={issue}/>
      <p>{t("You can replay recorded cases without Docker.", "无需 Docker 也可以回放已录制的用例。")}</p>
    </div>
    <DesignButton onClick={() => refresh(n => n + 1)}><RefreshCw size={14}/>{t("Check again", "重新检测")}</DesignButton>
  </div>
}

function StageTimer() {
  const { t } = useLabels()
  const [seconds, setSeconds] = useState(0)
  useEffect(() => {
    const start = performance.now()
    const timer = window.setInterval(() => setSeconds(Math.floor((performance.now() - start) / 1000)), 1000)
    return () => clearInterval(timer)
  }, [])
  return <span role="timer" aria-live="off">{seconds} {t("s", "秒")}</span>
}

function preparing(state: Service["state"]) {
  return state === "checking" || state === "colima" || state === "pulling" || state === "starting"
}

function bytes(value: number) {
  if (value < 1000) return `${value} B`
  if (value < 1e6) return `${(value / 1000).toFixed(1)} kB`
  return `${(value / 1e6).toFixed(1)} MB`
}

function percentage(download: Service["download"]) {
  if (!download?.total) return undefined
  return Math.min(100, Math.floor(100 * download.current / download.total))
}

function ImageDownload({ service }: { service: Service }) {
  const { t } = useLabels()
  const d = service.download
  const percent = percentage(d)
  const label = t("Image download progress", "镜像下载进度")
  return <div className="image-download">
    <code>{service.image?.split("@")[0]}</code>
    <progress aria-label={label} value={percent} max={100}/>
    <div>
      <span>{d?.total ? `${bytes(d.current)} / ${bytes(d.total)}`
        : d?.current ? t(`${bytes(d.current)} received`, `已接收 ${bytes(d.current)}`)
        : t("Checking image size…", "正在获取镜像大小…")}</span>
      {percent != null ? <b>{percent}%</b>
        : d && <span>{t(`${d.complete} of ${d.layers} layers`, `已完成 ${d.complete}/${d.layers} 层`)}</span>}
    </div>
  </div>
}

export function RunProgress({ progress }: { progress?: Progress }) {
  const { label, t } = useLabels()
  const current = progress?.services.find(s => preparing(s.state))
  if (!current || progress?.phase) return <>{t("Running Codel…", "正在运行 Codel…")}</>
  const name = label(current.service)
  const pulling = current.state === "pulling"
  const colima = current.state === "colima"
  const message = colima ? t("Starting Colima…", "正在启动 Colima…")
    : pulling ? t(`Downloading the ${name} image…`, `正在下载 ${name} 镜像…`)
    : current.state === "checking" ? t("Checking Docker…", "正在检查 Docker…")
    : t(`Starting ${name}…`, `正在启动 ${name}…`)
  return <>
    <strong>{message} <StageTimer key={current.service + current.state}/></strong>
    {pulling && <ImageDownload service={current}/>}
    {colima && <p>{t("On first launch, Colima may need to download its virtual machine image.", "首次启动时，Colima 可能需要下载虚拟机镜像。")}</p>}
  </>
}

export function DockerStatus({ scenario, run, progress, session, busy }: {
  scenario: Scenario; run?: Run; progress?: Progress; session: Session; busy: boolean
}) {
  const { label, t } = useLabels()
  const states: Record<Service["state"], string> = {
    checking: t("Checking Docker", "正在检查 Docker"), colima: t("Starting Colima", "正在启动 Colima"),
    pulling: t("Downloading image", "正在下载镜像"),
    retrying: t("Reconnecting", "正在重新连接"), starting: t("Starting", "正在启动"), ready: t("Running", "运行中"),
    cleaning: t("Cleaning up", "正在清理"), removed: t("Removed", "已清理"),
    cleanupFailed: t("Cleanup failed", "清理失败"), failed: t("Failed to start", "启动失败"),
  }
  const phases = {
    evaluating: t("Evaluating policy", "正在运行策略"), dispatching: t("Sending actions", "正在投递动作"),
    verifying: t("Reading back messages", "正在回读消息"),
  }
  const services = (progress ?? run?.progress)?.services ?? []
  const state = (item: Service) => {
    if (!progress && item.state === "failed" && run?.problem === "engine")
      return t("Docker unavailable", "Docker 不可用")
    if (!progress && item.state === "failed" && run?.problem === "pull")
      return t("Image download failed", "镜像下载失败")
    const percent = percentage(item.download)
    if (item.state === "pulling" && percent != null) return `${states.pulling} · ${percent}%`
    if (item.state !== "ready") return states[item.state]
    if (!progress && !session.services.some(s => s.container === item.container && s.host === item.host))
      return t("Used in last run", "上次运行使用")
    return item.reused ? t("Reused", "已复用") : states.ready
  }
  const expected = scenario.containers.map(label)
  if (scenario.kafka) expected.push(t("Kafka on matching actions", "命中投递动作时启动 Kafka"))
  const deliveries = run?.deliveries ?? []
  return <div className="docker-status">
    <div className="service-line" role="status">
      {progress ? <LoaderCircle size={16} className="spin"/> : <Box size={16}/>}
      <strong>{t("Containers", "容器")}</strong>
      {services.map(item => <details key={item.service} className="service" data-state={item.state}>
        <summary>{label(item.service)} · {state(item)} {item.host && <code>{item.host}</code>}</summary>
        {item.container && <code>{t("Container ID", "容器 ID")} · {item.container.slice(0, 12)}</code>}
        <ol>{item.timeline?.map((step, i, timeline) => <li key={i}>
          {states[step.state]} {step.state === "pulling" && <code>{item.image?.split("@")[0]}</code>} · {" "}
          {progress && i === timeline.length - 1 && preparing(step.state)
            ? <StageTimer/> : <>{step.elapsed} {t("s", "秒")}</>}
        </li>)}</ol>
      </details>)}
      {progress?.phase ? phases[progress.phase] : !services.length && (
        progress ? t("Preparing run", "正在准备运行")
        : run?.record ? t("No containers used", "本次未使用容器")
        : expected.join(" · ") || t("No containers required", "无需启动容器")
      )}
      <SessionBar session={session} busy={busy}/>
      {!progress && !!deliveries.length && <span className="confirmed">
        <CheckCircle2 size={15}/>{t("Kafka delivery verified", "Kafka 投递已验证")}
      </span>}
    </div>
    <SetupNotice run={run}/>
    {!progress && deliveries.map(({ topic, message, provider }) =>
      <details key={message.delivery_id}>
        <summary>{t("Consumed message", "已回读的消息")} · <code>{topic}</code></summary>
        <Source to={"provider." + provider}>{provider}</Source>
        <JsonBlock compact label={topic} source={pretty(message)}/>
      </details>)}
  </div>
}
