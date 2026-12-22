# Executable policy adapters

Use a trusted plugin to import a policy, edit a copy and produce a native change
package. The CLI runs each plugin locally, without the daemon. A plugin runs
with the invoking user's permissions. Only install binaries you trust.

## Installation

The [standalone installer](README.md#installation) defaults to `~/.corint/`.
For an adapter named `demo`, use this layout under that root or the custom
prefix supplied via `--prefix` or `CORINT_INSTALL_PREFIX`.

```text
bin/codel
bin/adapters/codel-adapter-demo
config/codel-adapter-demo/demo.yaml
```

If you use `CODEL_INSTALL_DIR` to set an exact executable directory, put
plugins in its `adapters/` subdirectory and configuration in its parent's
`config/` directory. `CODEL_HOME` controls runtime data only.

Discovery starts at the resolved CLI executable, independent of the current
directory and PATH. Use regular executable files. IDs contain lowercase ASCII
letters and digits, with single hyphens between groups. Listing reads filenames
only. Inspecting launches the executable and checks its identity and protocol.

```sh
codel adapter list
codel adapter inspect --adapter demo
```

A live operation reads the default configuration or a file selected with
`--config` inside the same configuration directory. Include the plugin's own
settings alongside the following host fields. Supply credential values through
the process environment. The host clears the inherited environment and passes
only the names selected by the current operation. Configuration and credentials
are omitted from inspect, export and verify requests.

```yaml
adapter_id: demo
environment:
  import: [DEMO_READ_PASSWORD]
  publish: [DEMO_WRITE_PASSWORD]
```

For persistent plugins, use a standalone executable or a Cargo installation
under the same prefix. A Homebrew link or npm launcher can point into a
version-specific directory. Check the actual CLI with `command -v codel`
and `codel adapter inspect --adapter demo` after installation.

For import, export, verify and publish, the host runs a pinned copy of the
executable. If the system temporary directory is mounted with `noexec`, set
`CODEL_ADAPTER_TMPDIR` to an existing, private, writable absolute directory
on a filesystem that permits execution. The host creates and cleans up a
separate workspace for each command.

## Workflow

Use a scope file supplied for your plugin. Choose new output directories for
new snapshots. Reusing an unchanged request and output returns the existing
receipt without fetching the source again. Preserve the entire import package.

```sh
codel adapter import --adapter demo --scope scope.json --out original
cp -R original/policy-set candidate
# Edit candidate, then check its behavior with tests or a backtest.
codel adapter export --adapter demo --source original --codel candidate --out proposed --offline
codel adapter verify --adapter demo --source original --package proposed --offline
```

Import writes `policy-set/`, `snapshot/` and `source-map.json`. A read-only
import cannot be exported. Export checks the candidate and stores `native/`,
`changes.json` and a frozen `codel-input/`. Keep packages private as they can
contain the entire source policy.

The host checks the file inventory, file hashes, adapter ID and binary hashes.
Verify repeats the export using the frozen input and compares the resulting
manifest, including the original request digest. A successful result proves
reproducibility for these inputs. Use [backtesting](backtesting.md) and a
reference implementation to evaluate business behavior. After a CLI or plugin
binary change, import afresh and regenerate the export for review.

Review the proposed changes before writing to the destination. Pass the
independently approved SHA-256 of `manifest.json` to bind publication to that
review. Both verify and publish accept `--expected-sha256`. Without it, local
checksums alone provide no evidence of approval.

```sh
codel adapter publish --adapter demo --package proposed --expected-sha256 "$APPROVED_SHA256"
```

Import and publish reject `--offline`. Offline mode does not sandbox a plugin.
Commands print JSON with `operation`, `protocol`, `ok` and `diagnostics`.
On success, `artifacts` contains the result. Check the exit status before use.

## Implementing a plugin

The [wire types](../../packages/codel-adapter-contract/src/lib.rs) define
protocol 1. Exchange one JSON object per line on stdin and stdout. Flush every
reply, keep each line within 1 MiB and exit after the operation or EOF. The
host allows 120 seconds for the exchange. It starts with this request and
expects a description that matches the installed ID.

```json
{"op":"describe","supported_protocols":[1]}
{"op":"describe","protocol":1,"adapter_id":"demo","adapter_version":"1","operations":["import","export","publish"],"source_formats":["demo"]}
```

The next request carries `protocol`, `op`, paths in `inputs`, optional
`config_path` and an optional staging directory in `output`. Write regular
files to that directory and return relative artifact names. The host owns
`manifest.json`, `manifest.sha256` and `codel-input/`.

| Operation | Input keys | Response artifacts |
| --- | --- | --- |
| import | scope | policy_set, snapshot, source_map and optional boolean read_only |
| export | source, codel | native, changes |
| publish | package | destination receipt |

Verify uses the plugin's export operation. Keep exports deterministic.
On failure return the same operation and protocol, `ok: false`, empty
artifacts and diagnostics with stable codes and safe messages.

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-22 | Cover executable discovery and temporary directory restrictions. |
| 2026-12-22 | Describe default and custom plugin installation locations. |
| 2026-12-22 | Document CLI installation, protocol 1 and offline package verification. |
