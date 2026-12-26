import { JsonBlock } from "./components/JsonView"
import { Source } from "./links"
import { pretty, useLabels, type Run } from "./model"

export default function Actions({ run }: { run: Run }) {
  const { t, language } = useLabels()
  const intents = run.record!.result.Ok.actions ?? []
  if (!intents.length) return <p>{t("No actions requested.", "本次未请求任何动作。")}</p>
  return <>
    {run.responseJson && <p>{t("Execution ID", "执行 ID")} · <code>{JSON.parse(run.responseJson).execution_id}</code></p>}
    {run.requestId && <p>{t("Request ID", "请求 ID")} · <code>{run.requestId}</code></p>}
    {intents.map(({ action, params }, i) => {
      const targets = run.plan?.filter(item => item.action === action) ?? []
      return <section className="check-row" key={i}>
        <h3><Source to={"action." + action}>{action}</Source></h3>
        {!targets.length && <>
          <p>{t("Intent only", "仅生成动作意图")}</p>
          <JsonBlock compact label={action} source={pretty(params ?? {})}/>
        </>}
        {targets.map(target => {
          const receipt = run.receipts?.find(r => r.provider === target.provider && r.action === action)
          const kafka = run.deliveries?.find(d => d.message.delivery_id === receipt?.delivery_id)
          const http = receipt && run.http?.[receipt.delivery_id]
          const state = receipt?.status === "SUCCEEDED"
            ? kafka ? t("Verified", "回读通过") : t("Delivered", "已投递")
            : receipt?.status ?? (run.mode === "docker" ? t("Unconfirmed", "未确认") : t("Preview", "模拟预览"))
          return <details key={target.provider} open>
            <summary><Source to={"provider." + target.provider}>{target.provider}</Source> ·
              <b className={receipt?.status === "SUCCEEDED" ? "delivered" : run.mode === "docker" ? "error" : ""}> {state}</b>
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
