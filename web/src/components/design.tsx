import { outcomeTone } from "../labels"
import {
  useId, useLayoutEffect, useRef, useState, type ComponentProps, type KeyboardEvent,
  type ReactNode, type RefObject,
} from "react"
import { createPortal } from "react-dom"
import * as Select from "@radix-ui/react-select"
import * as Tooltip from "@radix-ui/react-tooltip"
import { Check, ChevronDown, LoaderCircle, X } from "lucide-react"
import { useLabels } from "../model"

export const TooltipProvider = Tooltip.Provider

type ButtonProps = ComponentProps<"button">
export function DesignButton({ variant = "secondary", className = "", ...props }: ButtonProps & {
  variant?: "primary" | "secondary" | "ghost" | "danger"
}) {
  return <button type="button" {...props} className={`design-button ${variant} ${className}`}/>
}

export function DesignIconButton({ label, children, className = "", ...props }: ButtonProps & { label: string }) {
  const [host, setHost] = useState<HTMLButtonElement | null>(null)
  return <Tooltip.Root>
    <Tooltip.Trigger asChild>
      <button type="button" {...props} ref={setHost} aria-label={label} className={"icon-button " + className}>{children}</button>
    </Tooltip.Trigger>
    <Tooltip.Portal container={host?.closest("dialog")}>
      <Tooltip.Content className="tooltip" sideOffset={5} collisionPadding={6}>{label}</Tooltip.Content>
    </Tooltip.Portal>
  </Tooltip.Root>
}

export function DesignSelect({ value, onChange, label, options, icon, disabled, compact = false }: {
  value: string; onChange: (next: string) => void; label: string; options: [string, string][]
  icon?: ReactNode; disabled?: boolean; compact?: boolean
}) {
  const [trigger, setTrigger] = useState<HTMLButtonElement | null>(null)
  return <Select.Root disabled={disabled} value={value || "__all"} onValueChange={next => onChange(next === "__all" ? "" : next)}>
    <Select.Trigger className={"design-select " + (compact ? "compact" : "design-field")}
      ref={setTrigger} aria-label={label}>
      {icon}<Select.Value/><Select.Icon asChild><ChevronDown size={14}/></Select.Icon>
    </Select.Trigger>
    <Select.Portal container={trigger?.closest("dialog")}>
      <Select.Content position="popper" sideOffset={4} collisionPadding={8} align={compact ? "end" : "start"} className="options">
        <Select.Viewport>
          {options.map(([key, text]) => <Select.Item className="option" key={key} value={key || "__all"}>
            <Select.ItemText>{text}</Select.ItemText>
            <Select.ItemIndicator><Check size={14}/></Select.ItemIndicator>
          </Select.Item>)}
        </Select.Viewport>
      </Select.Content>
    </Select.Portal>
  </Select.Root>
}

function useDesignOverlayFocus(ref: RefObject<HTMLDialogElement | null>) {
  useLayoutEffect(() => {
    const node = ref.current!
    const trigger = document.activeElement
    node.showModal()
    // Keep the initial focus off the close button so a tooltip cannot consume Escape.
    node.querySelector<HTMLElement>("h2")?.focus({ preventScroll: true })
    return () => {
      node.close()
      // A confirmation and its parent can unmount in the same React commit.
      // Wait for both to leave the top layer before focusing the surviving trigger.
      queueMicrotask(() => {
        if (trigger instanceof HTMLElement && trigger.isConnected && document.activeElement === document.body)
          trigger.focus({ preventScroll: true })
      })
    }
  }, [ref])
}

export function DesignDialog({ title, close, children, dialogRef, className = "", style, confirm }: {
  title: string; close: () => void; children: ReactNode; dialogRef?: RefObject<HTMLDialogElement | null>
  className?: string; style?: React.CSSProperties; confirm?: boolean
}) {
  const inner = useRef<HTMLDialogElement>(null)
  const ref = dialogRef ?? inner
  const id = useId()
  const { t } = useLabels()
  useDesignOverlayFocus(ref)
  return createPortal(<dialog className={className} style={style} ref={ref} aria-modal="true"
    role={confirm ? "alertdialog" : "dialog"} aria-labelledby={id}
    onCancel={e => { e.preventDefault(); close() }}
    onKeyDown={e => {
      if (e.key === "Escape" && !e.defaultPrevented && e.currentTarget.querySelector("[role=tooltip]")) {
        e.preventDefault()
        close()
      }
    }}
    onClick={e => {
      if (e.currentTarget !== e.target) return
      const r = e.currentTarget.getBoundingClientRect()
      if (e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom) close()
    }}>
    <div className="panel-title"><h2 id={id} tabIndex={-1}>{title}</h2>
      <DesignIconButton label={t("Close", "关闭")} onClick={close}><X size={18}/></DesignIconButton>
    </div>
    {children}
  </dialog>, document.body)
}

export function Loading({ children }: { children: ReactNode }) {
  return <div className="empty" role="status"><LoaderCircle className="spin" aria-hidden="true"/>{children}</div>
}

export function DesignAlert({ children, danger = false }: { children: ReactNode; danger?: boolean }) {
  return <div className="alert" role={danger ? "alert" : "status"} data-tone={danger ? "danger" : "warning"}>{children}</div>
}

export function DesignTabs({ tabs, label, value, change, id }: {
  id: string; tabs: [string, number?][]; label: string; value: number; change: (index: number) => void
}) {
  function handleTabKeyDown(e: KeyboardEvent) {
    const next = new Map([
      ["ArrowLeft", (value + tabs.length - 1) % tabs.length], ["ArrowRight", (value + 1) % tabs.length],
      ["Home", 0], ["End", tabs.length - 1],
    ]).get(e.key)
    if (next === undefined) return
    e.preventDefault()
    change(next)
    document.getElementById(id + "-tab-" + next)?.focus()
  }
  return <div className="tabs" role="tablist" aria-label={label} onKeyDown={event => handleTabKeyDown(event)}>
    {tabs.map(([text, count], i) =>
      <button key={i} role="tab" id={id + "-tab-" + i} aria-controls={id + "-panel"}
        aria-selected={value === i} tabIndex={value === i ? 0 : -1} onClick={() => change(i)}>
        {text}{count != null && <small>{count}</small>}
      </button>)}
  </div>
}

export function DesignBadge({ value }: { value: string }) {
  const { label } = useLabels()
  return <span className="badge" title={value} data-tone={outcomeTone(value)}>{label(value)}</span>
}
