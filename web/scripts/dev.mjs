// Development only. Production still serves the bundled UI directly from Rust.
import { spawn } from "node:child_process"
import { once } from "node:events"
import { existsSync, readdirSync, watch } from "node:fs"
import { join, resolve } from "node:path"
import { createInterface } from "node:readline"
import { fileURLToPath } from "node:url"
import react from "@vitejs/plugin-react"
import { createServer, normalizePath } from "vite"

const root = fileURLToPath(new URL("../", import.meta.url))
const repo = resolve(root, "..")
const brand = join(repo, "assets/brand")
const children = new Set()
const watchers = []
let vite, backend, proxyOptions, timer
let closing = false
let building = false
let pending = false

function launch(command, args) {
  const child = spawn(command, args, { cwd: repo, stdio: ["ignore", "pipe", "inherit"] })
  children.add(child)
  child.once("close", () => children.delete(child))
  return child
}

// Use Cargo's executable path even with a custom target directory or platform.
async function build() {
  const cargo = launch("cargo", ["build", "--locked", "-p", "codel-cli", "--bin", "codel",
    "--features", "all-connectors", "--message-format=json-render-diagnostics"])
  const done = once(cargo, "close")
  let executable
  createInterface({ input: cargo.stdout }).on("line", line => {
    const artifact = JSON.parse(line)
    if (artifact.target?.name === "codel" && artifact.executable) executable = artifact.executable
  })
  const [code] = await done
  if (code !== 0 || !executable) throw Error("Could not build codel-cli")
  return executable
}

async function startBackend() {
  const executable = await build()
  if (closing) return
  const child = launch(executable, ["playground", "--examples", "--no-open", "--port", "0"])
  const lines = createInterface({ input: child.stdout })
  try {
    for await (const line of lines) {
      if (!line.startsWith("http://127.0.0.1:")) continue
      const url = new URL(line)
      const token = new URLSearchParams(url.hash.slice(1)).get("token")
      if (!token || url.hostname !== "127.0.0.1" || !url.port) break
      child.once("close", () => {
        if (!closing && backend?.child === child) {
          console.error("Rust Playground stopped unexpectedly")
          void stop(1)
        }
      })
      console.log("Rust Playground running at " + url.origin)
      return { child, origin: url.origin, token }
    }
    throw Error("Rust Playground did not provide a launch URL")
  } catch (error) {
    child.kill()
    throw error
  }
}

async function rebuild() {
  if (closing) return
  if (building) { pending = true; return }
  building = true
  try {
    const next = await startBackend()
    if (closing) return
    const previous = backend
    backend = next
    proxyOptions.target = next.origin
    previous.child.kill()
    vite.ws.send({ type: "full-reload" })
  } catch (error) {
    if (!closing) console.error(error.message + ". Keeping the previous backend until the next save.")
  } finally {
    building = false
    if (pending) { pending = false; schedule() }
  }
}

function schedule() {
  clearTimeout(timer)
  timer = setTimeout(rebuild, 300)
}

function watchRust() {
  const packages = join(repo, "packages")
  for (const name of readdirSync(packages)) {
    const dir = join(packages, name)
    if (!existsSync(join(dir, "Cargo.toml")) || !existsSync(join(dir, "src"))) continue
    watchers.push(watch(join(dir, "src"), { recursive: true }, (_, file) => {
      if (file?.endsWith(".rs")) schedule()
    }))
    watchers.push(watch(dir, (_, file) => {
      if (file === "Cargo.toml" || file?.endsWith(".rs")) schedule()
    }))
  }
  watchers.push(watch(repo, (_, file) => {
    if (file === "Cargo.toml" || file === "Cargo.lock") schedule()
  }))
}

async function stop(code) {
  if (closing) return
  closing = true
  process.exitCode = code
  clearTimeout(timer)
  for (const watcher of watchers) watcher.close()
  for (const child of children) child.kill()
  await vite?.close()
}

for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) process.on(signal, () => void stop(0))

async function main() {
  backend = await startBackend()
  if (closing) return
  // The tab keeps its first launch credential through Rust restarts. Only
  // translate a request that already has the correct local origin and token.
  const token = backend.token
  const link = "/#token=" + token
  vite = await createServer({
    root, configFile: false, envFile: false,
    plugins: [react(), {
      name: "codel-dev-brand",
      // The production HTML references the shared brand directory above web/.
      transformIndexHtml: html => html.replace("../assets/brand/", "/@fs/" + normalizePath(brand) + "/"),
    }],
    server: {
      host: "127.0.0.1", port: 3200, cors: false,
      strictPort: process.argv.includes("--strict-port"),
      open: process.argv.includes("--no-open") ? false : link,
      fs: { allow: [root, brand] },
      proxy: {
        "/api/v1/": {
          target: backend.origin, changeOrigin: true,
          configure(_, options) { proxyOptions = options },
          bypass(req) {
            const host = "127.0.0.1:" + req.socket.localPort
            if (req.headers.host !== host ||
                ((req.method === "POST" || req.headers.origin) && req.headers.origin !== "http://" + host) ||
                req.headers.authorization !== "Bearer " + token) return false
            if (req.headers.origin) req.headers.origin = backend.origin
            req.headers.authorization = "Bearer " + backend.token
          },
        },
      },
    },
  })
  if (closing) return vite.close()
  await vite.listen()
  if (closing) return
  watchRust()
  const url = new URL(link, vite.resolvedUrls.local[0])
  console.log("Codel Playground · private development URL\n" + url.href)
}

main().catch(error => {
  if (!closing) {
    console.error(error.message)
    void stop(1)
  }
})
