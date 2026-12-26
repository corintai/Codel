import { useEffect, useEffectEvent, useLayoutEffect, useState } from "react"

export function usePreference(key: string, fallback: string, choices?: readonly string[]) {
  function read() {
    try {
      const value = localStorage.getItem(key)
      if (value && (!choices || choices.includes(value))) return value
    } catch { /* Storage can be disabled in a private browser. */ }
    return fallback
  }
  const [value, set] = useState(read)
  const sync = useEffectEvent((event: StorageEvent) => {
    if (!event.key || event.key === key) set(read())
  })
  useEffect(() => {
    window.addEventListener("storage", sync)
    return () => window.removeEventListener("storage", sync)
  }, [])
  function update(next: string) {
    set(next)
    try { localStorage.setItem(key, next) } catch { /* Keep the in-memory choice. */ }
  }
  return [value, update] as const
}

// Display choices can accompany any page. Following a shared URL must not
// overwrite the recipient's defaults. Only explicit selections persist.
export function useDisplayPreference(param: "lang" | "theme", key: string, fallback: string, choices: string[]) {
  const [saved, save] = usePreference(key, fallback, choices)
  const [initial] = useState(saved)
  function read() {
    const value = new URLSearchParams(location.search).get(param)
    return value && choices.includes(value) ? value : undefined
  }
  const [override, setOverride] = useState(read)
  const restore = useEffectEvent(() => setOverride(read() ?? initial))
  useLayoutEffect(() => {
    window.addEventListener("popstate", restore)
    return () => window.removeEventListener("popstate", restore)
  }, [])
  function choose(value: string) {
    const url = new URL(location.href)
    url.searchParams.set(param, value)
    if (url.href !== location.href) window.history.pushState(window.history.state, "", url)
    setOverride(value)
    save(value)
  }
  return [override ?? saved, choose] as const
}

export function useTheme() {
  const choice = useDisplayPreference("theme", "codel.theme", "system", ["system", "light", "dark"])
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
