import { useState } from "react"
import { api, post } from "./api"
import { DesignAlert, DesignButton, DesignDialog } from "./components/design"
import { useLabels, type Catalog } from "./model"

type Request = { drivers: string; resume: () => void }

// The page stays mounted across the backend restart. In particular, do not
// persist drafts or sensitive requests in browser storage just to upgrade.
export function useUpgrade(catalog: Catalog) {
  const { t } = useLabels()
  const [full, setFull] = useState(catalog.edition === "full")
  const [pending, setPending] = useState<Request>()
  const [stage, setStage] = useState<"install" | "restart">()
  const [failure, setFailure] = useState<string>()
  const offer = catalog.upgrade
  const cargo = offer?.method === "cargo"
  const size = offer?.bytes ? ` (${(offer.bytes / 1048576).toFixed(1)} MiB)` : ""
  function request(drivers: string, resume: () => void) {
    setFailure(undefined)
    setPending({ drivers, resume })
  }
  function close() {
    if (!stage) setPending(undefined)
  }
  async function installed() {
    const response = await api("/api/v1/project", { signal: AbortSignal.timeout(4000) })
    if (!response.ok) return false
    const current: Catalog = await response.json()
    return current.edition === "full" && catalog.version === current.version && catalog.snapshot === current.snapshot
  }
  async function install() {
    if (!pending || stage || !offer?.available) return
    setStage("install")
    setFailure(undefined)
    try {
      if (!await installed()) {
        const result = await post("upgrade", { confirm: "install-full", version: catalog.version })
        if (!result.ok) {
          setFailure(result.status === 409 ? t("Another operation is running. Try again when it finishes.", "有其他操作正在进行，请稍后重试。")
            : t("Could not install Full. Check the terminal for details. You can retry or replay the case.", "未能安装完整版，请查看终端中的详细信息。可以重试或回放用例。"))
          return
        }
        setStage("restart")
        let ready = false
        for (let i = 0; i < 60; i++) {
          await new Promise(resolve => setTimeout(resolve, 250))
          if (await installed().catch(() => false)) { ready = true; break }
        }
        if (!ready) throw Error()
      }
      setFull(true)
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
      <p>{cargo
        ? t("Cargo will build Full from the matching GitHub tag. This may take several minutes.", "Cargo 将从 GitHub 对应版本的源码编译完整版，可能需要几分钟。")
        : t(`Download Full${size} from GitHub Releases and replace the installed CLI. You can roll back with codel upgrade --rollback.`, `将从 GitHub Releases 下载完整版${size} 并替换当前 CLI。可用 codel upgrade --rollback 回滚。`)}</p>
      <code>{catalog.version} · {offer.path}</code>
      <p>{t("Playground will reconnect and run this request with Docker. Your edits and run history stay in this tab.", "Playground 将自动重连并用 Docker 继续执行。当前标签页会保留编辑内容和运行历史。")}</p>
    </> : offer?.method === "source" || offer?.edition === "custom" ?
      <p>{t("Rebuild this source installation with", "请从源码重新编译并启用")} <code>--features all-connectors</code>.</p> :
      <p>{t("This package manager distributes Standard only. Install Full separately from the official release.", "该包管理器仅提供标准版。请从官方发布页单独安装完整版。")} <a href="https://github.com/corintai/Codel/releases" target="_blank" rel="noreferrer">GitHub Releases</a></p>}
    {failure && <DesignAlert danger>{failure}</DesignAlert>}
    {stage && <p role="status">{stage === "restart" ? t("Reconnecting…", "正在重新连接…") :
      cargo ? t("Building with Cargo…", "正在使用 Cargo 编译…") : t("Downloading and verifying Full…", "正在下载并校验完整版…")}</p>}
    <div className="tools">
      <DesignButton disabled={!!stage} onClick={close}>{t("Cancel", "取消")}</DesignButton>
      {offer?.available && <DesignButton variant="primary" disabled={!!stage} onClick={install}>
        {failure ? t("Retry", "重试") : t("Upgrade and run", "升级并运行")}
      </DesignButton>}
    </div>
  </DesignDialog>
  return { full, request, dialog }
}
