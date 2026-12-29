import { api } from "./api"
import { useCallback, useEffect, useRef, useState } from "react"
import { DesignButton, DesignSelect } from "./components/design"
import { useLabels, type Service } from "./model"

type Lease = { services: Service[]; remaining: number }

export function useSession() {
  const [id] = useState(() => crypto.randomUUID())
  const [reuse, enable] = useState(true)
  const [active, setActive] = useState(false)
  const [ending, setEnding] = useState(false)
  const [error, setError] = useState<"end" | "status">()
  const [lease, setLease] = useState<Lease>({ services: [], remaining: 0 })
  const sequence = useRef(0)
  const closing = useRef(false)
  // Selecting reuse alone does not start a container or start polling.
  function start() {
    if (!reuse) return
    setActive(true)
    return id
  }
  const sync = useCallback(async (end = false) => {
    // A preview may complete after its dialog closes. Its status refresh
    // must never supersede an in-flight teardown.
    if (closing.current) return
    closing.current = end
    const seq = ++sequence.current
    if (end) setEnding(true)
    try {
      const response = await api("/api/v1/session", {
        method: "POST", keepalive: end, headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ session: id, action: end ? "end" : "status" }),
      })
      if (!response.ok) throw Error()
      const next = await response.json()
      if (seq === sequence.current) {
        setLease(next)
        setActive(!end && (next.remaining > 0 || next.services.length > 0))
        setError(previous => !end && previous === "end" ? previous : undefined)
        if (end) enable(false)
      }
    } catch {
      if (seq === sequence.current) setError(end ? "end" : "status")
    } finally {
      if (end) { closing.current = false; setEnding(false) }
    }
  }, [id])
  useEffect(() => {
    if (!active || ending) return
    const close = () => void sync(true)
    const timer = window.setInterval(() => void sync(), 10000)
    window.addEventListener("pagehide", close)
    return () => {
      clearInterval(timer)
      window.removeEventListener("pagehide", close)
    }
  }, [active, ending, sync])
  return { ...lease, reuse, active, ending, error, enable, start, sync }
}

export type Session = ReturnType<typeof useSession>

export function SessionBar({ session, busy }: { session: Session; busy: boolean }) {
  const { t, label } = useLabels()
  const { services, reuse, active, remaining, ending, error, enable, sync } = session
  return <div className="session-bar">
    <DesignSelect compact label={t("Container lifetime", "容器生命周期")} disabled={busy || ending}
      value={reuse ? "keep" : "once"} onChange={v => {
        if (v === "once" && active) void sync(true)
        else enable(v === "keep")
      }}
      options={[["once", t("Clean up after run", "运行后清理")], ["keep", t("Reuse in this tab", "标签页内复用")]]}/>
    {reuse && <>
      {error ? <span role="alert">{error === "end" ? t("Cleanup was not confirmed. Check Docker.", "未确认清理成功，请检查 Docker。") :
          t("Cannot refresh session", "无法刷新会话")}</span>
        : services.length ? <>
          {services.map(s => <code key={s.service} title={s.host}>{label(s.service)}</code>)}
          <span>{t("Idle cleanup in", "空闲清理倒计时")} {Math.ceil(remaining / 60)} {t("min", "分钟")}</span>
        </> : <span>{t("Keep up to 3 containers for 10 idle minutes", "最多复用 3 个容器，空闲 10 分钟后清理")}</span>}
      {active && <DesignButton variant="ghost" disabled={busy || ending} onClick={() => void sync(true)}>
        {ending ? t("Cleaning up…", "正在清理…") : t("End session", "结束会话")}
      </DesignButton>}
    </>}
  </div>
}
