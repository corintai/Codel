import { useEffect, useLayoutEffect, useState } from "react"

export function usePreference(key: string, fallback: string, choices?: readonly string[]) {
  function read() {
    try {
      const value = localStorage.getItem(key)
      if (value && (!choices || choices.includes(value))) return value
    } catch { /* Storage can be disabled in a private browser. */ }
    return fallback
  }
  const [value, set] = useState(read)
  useEffect(() => {
    const sync = (event: StorageEvent) => { if (!event.key || event.key === key) set(read()) }
    window.addEventListener("storage", sync)
    return () => window.removeEventListener("storage", sync)
  })
  function update(next: string) {
    set(next)
    try { localStorage.setItem(key, next) } catch { /* Keep the in-memory choice. */ }
  }
  return [value, update] as const
}

export function useTheme() {
  const choice = usePreference("codel.theme", "system", ["system", "light", "dark"])
  const [theme] = choice
  useLayoutEffect(() => {
    const query = matchMedia("(prefers-color-scheme: dark)")
    const sync = () => {
      document.documentElement.dataset.theme = theme === "system" ? (query.matches ? "dark" : "light") : theme
    }
    sync()
    query.addEventListener("change", sync)
    return () => query.removeEventListener("change", sync)
  }, [theme])
  return choice
}
