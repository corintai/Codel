import { Box, CheckCircle2, LoaderCircle } from "lucide-react"
import { pretty, useLabels, type Progress, type Run, type Scenario, type Service } from "./model"
import { SessionBar, type Session } from "./session"
import { JsonBlock } from "./components/JsonView"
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
        const timeline = [...(services[index]?.timeline ?? []), { state: event.state, elapsed: event.elapsed }]
        const item = { ...services[index], ...event, timeline }
        if (index < 0) services.push(item)
        else services[index] = item
        progress = { services }
      } else progress = { ...progress, phase: event.phase }
      update(progress)
    }
  }
}

export function DockerStatus({ scenario, run, progress, session, busy }: {
  scenario: Scenario; run?: Run; progress?: Progress; session: Session; busy: boolean
}) {
  const { label, t } = useLabels()
  const states: Record<Service["state"], string> = {
    retrying: t("Reconnecting", "正在重新连接"), starting: t("Starting", "正在启动"), ready: t("Running", "运行中"),
    cleaning: t("Cleaning up", "正在清理"), removed: t("Removed", "已清理"),
    cleanupFailed: t("Cleanup failed", "清理失败"), failed: t("Failed to start", "启动失败"),
  }
  const phases = {
    evaluating: t("Evaluating policy", "正在运行策略"), dispatching: t("Sending to Kafka", "正在投递到 Kafka"),
    verifying: t("Reading back messages", "正在回读消息"),
  }
  const services = (progress ?? run?.progress)?.services ?? []
  const state = (item: Service) => {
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
        <ol>{item.timeline?.map((step, i) => <li key={i}>
          {states[step.state]} · {step.elapsed} {t("s", "秒")}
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
    {!progress && deliveries.map(({ topic, message, provider }) =>
      <details key={message.delivery_id}>
        <summary>{t("Consumed message", "已回读的消息")} · <code>{topic}</code></summary>
        <Source to={"provider." + provider}>{provider}</Source>
        <JsonBlock compact label={topic} source={pretty(message)}/>
      </details>)}
  </div>
}
