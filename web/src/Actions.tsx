import { useContext } from "react"
import { ChevronRight } from "lucide-react"
import { JsonBlock } from "./components/JsonView"
import { Binding, PolicyContext, Source } from "./links"
import { pretty, useLabels, type Decision, type Run } from "./model"
import { sameValue } from "./request"

function targetsFor(run: Run, action: string) {
  return (run.plan ?? []).filter(item => item.action === action).map(target => {
    const receipt = run.receipts?.find(r => r.provider === target.provider && r.action === action)
    const kafka = receipt && run.deliveries?.find(d => d.message.delivery_id === receipt.delivery_id)
    const http = receipt && run.http?.[receipt.delivery_id]
    const status = receipt?.status ?? (!run.replay && (run.mode === "docker" || run.deliveryTest) ? "UNKNOWN" : "PREVIEW")
    return { target, receipt, kafka, http, status: kafka && status === "SUCCEEDED" ? "VERIFIED" : status }
  })
}

function deliveryStatus(run: Run, targets: ReturnType<typeof targetsFor>) {
  if (!targets.length) return run.problem === "planning" ? "PLAN_ERROR" : "INTENT"
  const statuses = new Set(targets.map(item => item.status))
  if (statuses.size === 1) return targets[0].status
  const delivered = statuses.has("SUCCEEDED") || statuses.has("VERIFIED")
  if (delivered) return targets.every(t => t.receipt?.status === "SUCCEEDED") ? "SUCCEEDED" : "PARTIAL"
  return statuses.has("FAILED") ? "FAILED" : "UNKNOWN"
}

function ActionStatus({ run, targets }: { run: Run; targets: ReturnType<typeof targetsFor> }) {
  const { t } = useLabels()
  const status = deliveryStatus(run, targets)
  const labels: Record<string, [string, string]> = {
    INTENT: [t("Intent only", "仅生成动作意图"), "neutral"],
    PREVIEW: [t("Preview", "模拟预览"), "info"],
    VERIFIED: [t("Verified", "回读通过"), "success"],
    SUCCEEDED: [t("Delivered", "已投递"), "success"],
    PARTIAL: [t("Partially delivered", "部分投递"), "warning"],
    PENDING: [t("Pending", "待投递"), "neutral"],
    IN_FLIGHT: [t("Delivering", "投递中"), "info"],
    FAILED: [t("Failed", "投递失败"), "danger"],
    PLAN_ERROR: [t("Planning failed", "生成投递计划失败"), "danger"],
    UNKNOWN: [t("Unconfirmed", "未确认"), "warning"],
  }
  const [text, tone] = labels[status] ?? labels.UNKNOWN
  return <b data-tone={tone}>{text}</b>
}

export function ActionSummary({ run, actions, open }: {
  run: Run; actions: Decision["actions"]; open: (index: number) => void
}) {
  const { t } = useLabels()
  if (!actions?.length) return <p>{t("No actions requested.", "本次未请求任何动作。")}</p>
  return <>{actions.map(({ action }, i) =>
    <button type="button" className="action" key={i} onClick={() => open(i)}
      title={t("View action details", "查看动作详情")}>
      <code>{action}</code><ActionStatus run={run} targets={targetsFor(run, action)}/><ChevronRight size={14}/>
    </button>)}</>
}

export default function Actions({ run, pipeline, row }: { run: Run; pipeline: string; row?: number }) {
  const { t, language } = useLabels()
  const { index } = useContext(PolicyContext)
  const intents = run.record!.result.Ok.actions ?? []
  if (!intents.length) return <p>{t("No actions requested.", "本次未请求任何动作。")}</p>
  return <>
    {intents.map(({ action, params }, i) => {
      const targets = targetsFor(run, action)
      const emit = `emit.${pipeline}.${row}.${action}`
      const dest = index?.destinations.get(emit)
      return <section className="check-row" key={i}>
        <h3 id={"decision-action-" + i} tabIndex={-1}>
          <Source to={[emit, "action." + action, `row.pipeline.${pipeline}.${row}`]}>{action}</Source>
        </h3>
        {dest && <Binding id={"destination." + dest}/>}
        {!targets.length && <>
          <p><ActionStatus run={run} targets={targets}/></p>
          <JsonBlock compact label={action} source={pretty(params ?? {})}/>
        </>}
        {params && targets.length > 0 && !targets.some(({ target, kafka, http }) => sameValue(params, http ?? kafka?.message ?? target.params)) &&
          <details><summary>{t("Action parameters", "动作参数")}</summary>
            <JsonBlock compact label={action} source={pretty(params)}/>
          </details>}
        {targets.map(item => {
          const { target, receipt, kafka, http } = item
          return <details key={target.provider} open>
            <summary><Source to={"provider." + target.provider}>{target.provider}</Source> ·{" "}
              <ActionStatus run={run} targets={[item]}/>
              {receipt?.elapsed_us != null && <small> · {(receipt.elapsed_us / 1000).toFixed(2)} ms</small>}
            </summary>
            {receipt && <dl>
              <div><dt>{t("Delivery ID", "投递 ID")}</dt><dd><code>{receipt.delivery_id}</code></dd></div>
              <div><dt>{t("Attempts", "尝试次数")}</dt><dd>{receipt.attempts}</dd></div>
              {receipt.timestamp_ms && <div><dt>{t("Last attempt", "最近投递")}</dt><dd>{new Date(receipt.timestamp_ms).toLocaleString(language)}</dd></div>}
              {receipt.error && <div><dt>{t("Error", "错误")}</dt><dd className="error">{receipt.error}</dd></div>}
            </dl>}
            {kafka && <p>Kafka · {kafka.topic} · Key <code>{kafka.message.delivery_id}</code></p>}
            <JsonBlock compact label={http ? "HTTP" : kafka ? "Kafka" : t("Projected parameters", "投递参数")}
              source={pretty(http ?? kafka?.message ?? target.params)}/>
          </details>
        })}
      </section>
    })}
  </>
}
