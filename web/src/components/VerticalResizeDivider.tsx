import { useRef } from "react"

export const limit = (n: number, min: number, max: number) => Math.round(Math.max(min, Math.min(n, max)))
export function VerticalResizeDivider({ reset, label, width, min, max, set, side = 1 }: {
  reset: () => void; label: string; width: number; min: number; max: number; set: (width: number) => void; side?: number
}) {
  const start = useRef(0)
  return <div className="splitter" role="separator" aria-label={label} aria-orientation="vertical"
    aria-valuemin={min} aria-valuemax={max} aria-valuenow={width} tabIndex={0}
    onDoubleClick={reset} onPointerDown={e => {
      if (e.button) return
      e.preventDefault()
      start.current = width - side * e.clientX
      e.currentTarget.setPointerCapture(e.pointerId)
    }} onPointerMove={e => {
      if (e.currentTarget.hasPointerCapture(e.pointerId)) set(limit(start.current + e.clientX * side, min, max))
    }} onKeyDown={e => {
      if (e.key === "Enter") reset()
      else if (e.key === "Home") set(min)
      else if (e.key === "End") set(max)
      else if (e.key === "ArrowLeft" || e.key === "ArrowRight")
        set(limit(width + side * (e.key === "ArrowLeft" ? -24 : 24), min, max))
      else return
      e.preventDefault()
    }}/>
}
