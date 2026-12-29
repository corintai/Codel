const local = new Intl.DateTimeFormat("sv-SE", {
  year: "numeric", month: "2-digit", day: "2-digit", hour: "2-digit",
  minute: "2-digit", second: "2-digit", hourCycle: "h23",
})

export function formatDateTime(input: number | Date = Date.now()) {
  return Number.isFinite(Number(input)) ? local.format(input) : "—"
}
