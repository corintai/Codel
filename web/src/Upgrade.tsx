import { useState } from "react"
import { api, post } from "./api"
import { DesignAlert, DesignButton, DesignDialog } from "./components/design"
import { useLabels, type Catalog } from "./model"

type Request = { drivers: string; resume: () => void }

// The page stays mounted across the backend restart. In particular, do not
// persist drafts or sensitive requests in browser storage just to upgrade.
export function useUpgrade(catalog: Catalog) {
  const { t } = useLabels()
  const [fullVersion, setFullVersion] = useState(catalog.edition === "full" ? catalog.version : undefined)
  const [pending, setPending] = useState<Request>()
  const [stage, setStage] = useState<"install" | "restart">()
  const [failure, setFailure] = useState<string>()
  const offer = catalog.upgrade
  const separate = offer?.method !== "standalone"
  function request(drivers: string, resume: () => void) {
    setFailure(undefined)
    setPending({ drivers, resume })
  }
  function close() {
    if (!stage) setPending(undefined)
  }
  async function installed() {
    const response = await api("/api/v1/project", { signal: AbortSignal.timeout(4000) })
    if (!response.ok) return
    const current: Catalog = await response.json()
    return current.edition === "full" && catalog.snapshot === current.snapshot ? current.version : undefined
  }
  async function install() {
    if (!pending || stage || !offer?.available) return
    setStage("install")
    setFailure(undefined)
    try {
      let version = await installed()
      if (!version) {
        const result = await post("upgrade", { confirm: "install-full", version: catalog.version })
        if (!result.ok) {
          setFailure(result.status === 409 ? t("Another operation is running. Try again when it finishes.", "有其他操作正在进行，请稍后重试。")
            : t("Could not install Full. Check the terminal for details. You can retry or replay the case.", "未能安装完整版，请查看终端中的详细信息。可以重试或回放用例。"))
          return
        }
        setStage("restart")
        for (let i = 0; i < 60; i++) {
          await new Promise(resolve => setTimeout(resolve, 250))
          version = await installed().catch(() => undefined)
          if (version) break
        }
        if (!version) throw Error()
      }
      setFullVersion(version)
      setPending(undefined)
      pending.resume()
    } catch {
      setFailure(t("Could not reconnect. Check the terminal and restart codel playground if necessary.", "未能重新连接，请检查终端，必要时重新启动 codel playground。"))
    } finally { setStage(undefined) }
  }
  const dialog = pending && <DesignDialog confirm className="confirm upgrade" close={close}
    title={t("Upgrade to Codel Full?", "升级到 Codel 完整版？")}>
    <p>{t("Live simulation requires", "实时模拟需要")} <strong>{pending.drivers}</strong>.</p>
    {offer?.available ? <>
      <p>{t("Download and verify the latest compatible Full release for this computer from GitHub Releases.",
        "从 GitHub Releases 下载适用于本机的最新兼容的稳定版 Full，并校验安装包。")}</p>
      <p>{separate
        ? t("Playground will use a separate Full installation. Your current CLI will stay in place.",
          "Playground 将使用单独安装的完整版，保留当前 CLI。")
        : t("This replaces the installed CLI. You can roll back with codel upgrade --rollback.",
          "将替换当前 CLI，可用 codel upgrade --rollback 回滚。")}</p>
      <code>{offer.path}</code>
      <p>{t("Playground will reconnect and run this request with Docker. Your edits and run history stay in this tab.", "Playground 将自动重连并用 Docker 继续执行。当前标签页会保留编辑内容和运行历史。")}</p>
    </> : offer?.edition === "custom" ?
      <p>{t("Rebuild this source installation with", "请从源码重新编译并启用")} <code>--features all-connectors</code>.</p> :
      <p>{t("Cannot determine the Full installation directory. Check your home directory and restart Playground.",
        "无法确定完整版安装目录。请检查主目录设置并重启 Playground。")}</p>}
    {failure && <DesignAlert danger>{failure}</DesignAlert>}
    {stage && <p role="status">{stage === "restart" ? t("Reconnecting…", "正在重新连接…") :
      t("Downloading and verifying Full…", "正在下载并校验完整版…")}</p>}
    <div className="tools">
      <DesignButton disabled={!!stage} onClick={close}>{t("Cancel", "取消")}</DesignButton>
      {offer?.available && <DesignButton variant="primary" disabled={!!stage} onClick={install}>
        {failure ? t("Retry", "重试") : t("Upgrade and run", "升级并运行")}
      </DesignButton>}
    </div>
  </DesignDialog>
  return { full: !!fullVersion, version: fullVersion ?? catalog.version, request, dialog }
}
