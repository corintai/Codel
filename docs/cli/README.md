# Codel CLI

[Install](#installation) · [First policy](#start-a-policy) · [Daemon](#reuse-a-policy-across-shell-calls) · [Catalog](#runtime-home-and-resource-catalog) · [Review changes](#review-policy-changes) · [Backtest](backtesting.md) · [Plugins](plugins.md) · [Agent tools](agent-tools.md)

## Installation

Codel provides prebuilt binaries for macOS and Linux (glibc) on x64 and ARM64.
No Rust toolchain is required.

### Download a release

Download the archive for your machine and `SHA256SUMS` from
[GitHub Releases](https://github.com/corintai/Codel/releases/latest).
Choose `darwin-arm64` for Apple Silicon, `darwin-x64` for Intel Macs,
`linux-arm64` for 64-bit ARM Linux or `linux-x64` for x86-64 Linux.

Run these commands from the download directory. Replace the Apple Silicon
filename with the one you downloaded. On Linux, use `sha256sum -c -` in
place of `shasum -a 256 -c -`.

```sh
archive=codel-cli-0.1.0-darwin-arm64.tar.gz
grep -F "  $archive" SHA256SUMS | shasum -a 256 -c - &&
  tar -xzf "$archive" &&
  mkdir -p "$HOME/.corint/bin" &&
  install -m 755 "${archive%.tar.gz}/codel" "$HOME/.corint/bin/codel"
export PATH="$HOME/.corint/bin:$PATH"
codel --version
```

Add `~/.corint/bin` to your shell profile to keep `codel` on your PATH.

### One-line installers

Homebrew installs the latest release from the [Corint tap](https://github.com/corintai/homebrew-tap).
You can also run
`bash scripts/install.sh` from a checkout containing the [installer](../../scripts/install.sh).

| Method | Command |
|---|---|
| curl | `curl -fsSL https://corint.ai/codel/install \| bash` |
| Homebrew | `brew install corintai/tap/codel` |
| npm (Node.js 18+) | `npm install -g @corint/codel-cli` |

The Bash installer checks SHA-256 and defaults to `~/.corint/bin`. Keep npm
optional dependencies enabled to install the correct executable.

For a specific release, pass its product version to the installer or npm.

```sh
curl -fsSL https://corint.ai/codel/install | bash -s -- --version 0.1.1
# Or use npm
npm install -g @corint/codel-cli@0.1.1
```

To inspect the installer before running it or choose a different directory,
download it first.

```sh
curl -fsSL https://corint.ai/codel/install -o install.sh
less install.sh
bash install.sh --prefix "$HOME/tools/corint"
export PATH="$HOME/tools/corint/bin:$PATH"
```

The Bash installer uses the first applicable setting in this table.
Supply absolute paths. Use [`codel plugin`](plugins.md) to manage plugins and run policy import, export, verification and publication independently of the CLI location.

| Setting | Executable |
| --- | --- |
| `--prefix DIR` | `DIR/bin/codel` |
| `CODEL_INSTALL_DIR=DIR` | `DIR/codel` |
| `CORINT_INSTALL_PREFIX=DIR` | `DIR/bin/codel` |
| Default | `~/.corint/bin/codel` |

The standalone installer records the executable digest in
`bin/.codel-standalone.sha256`. Upgrade and rollback refresh that record.
Unrelated Cargo installations in the same prefix can coexist with Codel.
Use an absolute `--prefix` on hosts without a home directory. If both
environment overrides are set, the installer warns and uses `CODEL_INSTALL_DIR`.

To move an existing installation, rerun the installer for the new prefix,
put its `bin` first in PATH and check `command -v codel`. Existing binaries
and plugins elsewhere stay in place. Set `CORINT_INSTALL_PREFIX` to select the plugin registry.
It defaults to `~/.corint`.
`codel upgrade` keeps the active installation in its original location.
Homebrew and npm manage their own directories. The [runtime home](#runtime-home-and-resource-catalog)
still defaults to `~/.corint/codel/` and can be set with `CODEL_HOME` or `--home`.

Use these manual upgrade commands if your CLI predates `codel upgrade`
(including the original 0.1.0 release).

| Method | Manual upgrade | Remove |
|---|---|---|
| curl | Run the installer again without `--version` | Remove `codel` from the chosen directory (default `~/.corint/bin`) |
| Homebrew | `brew update && brew upgrade corintai/tap/codel` | `brew uninstall corintai/tap/codel` |
| npm | `npm install -g @corint/codel-cli@latest` | `npm uninstall -g @corint/codel-cli` |
| Cargo (from an updated checkout) | `cargo install --locked --path packages/codel-cli --root "${CORINT_INSTALL_PREFIX:-$HOME/.corint}" --force` | `cargo uninstall --root "${CORINT_INSTALL_PREFIX:-$HOME/.corint}" codel-cli` |

Run `command -v codel` to check which installation your shell uses.
The Bash installer leaves your shell profiles unchanged.

If a saved copy of the Bash installer reports `CLI version check failed`
when installing a release that displays its edition, download the current
installer and use the same prefix. Include `--full` to keep Full.

## Offline specification and agent skill

The executable embeds the full language specification and the Codel Toolkit
skill. The CLI archive and the main npm package also contain `spec/` and
`skills/codel-toolkit/`. Installing or upgrading the CLI does not search
for agents or change their configuration.

```sh
codel spec                         # print the language index
codel spec --path                  # locate versions.json and all versions
codel spec --export ./spec         # copy to a new or empty directory
codel skill                        # print SKILL.md
codel skill --path                 # locate the toolkit
codel skill --export ./skills/codel-toolkit
```

Keep exported directories in the layout above so the skill's relative links
to the spec work. The language version in a policy selects the corresponding
subdirectory of `spec/`. The CLI product version identifies the bundle.

On macOS and Linux, `codel spec --path` prints the absolute path to
`~/.corint/codel/spec` and `codel skill --path` prints the absolute path to
`~/.corint/codel/skills/codel-toolkit`. Either command refreshes both paths
to the same CLI bundle. Run either command after upgrading. The CLI
preserves existing user directories and unrelated links.

Both the spec and toolkit are stored in
`~/.corint/codel/.bundles/<version>-<hash>/` on first use of `--path` or
`--link`. Use `--export` for editable copies. Reading the index or exporting
files does not require a home directory.

To enable the toolkit, choose the skills directory your agent reads.
For example, if it uses `~/.agents/skills`, run

```sh
codel skill --link "$HOME/.agents/skills"
```

The command links `codel-toolkit` to the stable toolkit path. The link
follows future bundle switches. Repeating the command is safe. The CLI
preserves existing files, directories and links to other targets, including
older links pinned directly to a version. To migrate a pinned link, inspect
it with `readlink`, remove only that symlink and rerun the command.

## Upgrade

```sh
codel upgrade --check             # Compare builds without installing
codel upgrade                     # Show the version change and ask for confirmation
codel upgrade --check --changelog # Include full release notes in the check
codel upgrade --version X.Y.Z     # Select an exact stable release, even an older one
codel upgrade --full              # Switch to Full at the installed version
codel upgrade --standard          # Switch back to Standard
codel upgrade --rollback          # Restore the previous standalone binary offline
```

Standard includes SQLite, local storage and HTTP/HTTPS. Full adds every
[optional connector](../runtime/connectors.md#build-selection). Inspect
`edition` and `connectors` with `codel capabilities`. The standalone installer
also accepts `--full`. With no edition flag, upgrades keep the current edition.
An edition switch uses the same build unless you explicitly supply `--version`.
Homebrew and npm publish Standard only. Install Full in a separate prefix
to keep those installations intact. Rebuild custom connector selections
from source. These builds support `upgrade --check` only.

For version changes, the CLI uses `curl` to fetch `version.json` from GitHub Releases. By default
it installs only a newer integer build. Use `--version` with a product version
such as `0.1.0`, optionally prefixed with `v`. Press Enter to cancel a change.

| Installation | What happens after confirmation |
|---|---|
| Standalone (curl or archive) | The embedded Bash installer verifies SHA-256. The CLI verifies the version and build, saves the current executable in `.codel.rollback/` beside `codel`, then atomically replaces it. Rollback verifies and consumes this backup. |
| Homebrew | Runs `brew update` and `brew upgrade corintai/tap/codel`. Only the latest formula is available. |
| Global npm | Installs the selected `@corint/codel-cli` version with optional dependencies enabled. Manage project-local packages in their project. |
| Cargo | Rebuilds `codel-cli` from the official Git tag with `cargo install --locked`, reuses the original install root and verifies the installed version and build. |
| Local build or untracked Cargo executable | Shows manual installation instructions. The CLI leaves development builds under `target/` untouched. |

The published 0.1.1 CLI requires a manual Cargo update. To use Cargo upgrades
and `--changelog` from this checkout, run the manual Cargo command above once.
Cargo upgrades require a Rust toolchain and a matching installation record
in the install root's `.crates2.json`. They leave your source checkout unchanged.

Package managers can lag behind GitHub Releases. If the installed build
differs from the selected one, the CLI reports an error. Use the package
manager to recover. If you select an older standalone release without
`upgrade`, use the manual installation commands to update again.

For automation, run `codel upgrade --check --json` and read `update_available`.
A successful check exits 0 even when an update is available. The report
includes `status`, `install_method`, `path`, `platform`, `current` and `target`.
Use `codel upgrade --yes --json` to install without prompting. Changes in
non-interactive or JSON mode require `--yes`. Runtime errors exit 1 and go
to stderr as JSON when requested.

Background checks and reminders are off by default. Use `codel upgrade --check`
at any time to check manually. Set `CODEL_UPDATE_CHECK=1` to let interactive
help and version commands check in the background at most once per 24 hours.
A later invocation can show a cached reminder. These checks never install
updates. `CODEL_NO_UPDATE_CHECK=1` overrides the opt-in. CI, redirected
streams, JSON output and policy operations skip background checks.

## Discover commands

Run `codel` or `codel --help` for the command list and a quick start.
Place options after the command. Use `codel execute --help` or
`codel help execute` to see its options and defaults. If you have the
original 0.1.0 release, use `codel --help` for the full list of options.

Help exits successfully and writes to stdout. Invalid arguments print usage
to stderr and exit with status 2 before the CLI reads policy files.

## Build from source

Build with `cargo build --locked -p codel-cli`. From the repository root use
the bundled pricing example to exercise the same [SDK](../sdk/rust.md)
as an embedded application.

```sh
policy=examples/policies/risk
data="$PWD/examples/test/risk/risk-pricing"
target/debug/codel validate --policy "$policy"
target/debug/codel resolve --policy "$policy"
target/debug/codel compile --policy "$policy"
target/debug/codel execute --policy "$policy" -f "$data/request.json" --fixture examples/test/empty.json
target/debug/codel test --policy "$policy" -f "$data/request.json" --expected "$data/expected.json"
target/debug/codel explain --policy "$policy" -f "$data/request.json" --fixture examples/test/empty.json --as-of 1767225600 --record /tmp/codel-record.json
target/debug/codel replay --policy "$policy" --record /tmp/codel-record.json
```

`--policy DIR` (`-p DIR`) selects a single policy directory. Omit it to use the
current working directory. Codel looks for exactly one of `registry.yaml`,
`registry.yml` and `registry.cdl` there. It does not search child directories.
Use `--entry` to select a specific Registry file.

`--facts FILE` (`-f FILE`) accepts an absolute path or a path relative to the
selected directory. These commands run the same request from a checkout.

```sh
target/debug/codel execute -p examples/policies/risk -f ../../test/risk/risk-pricing/request.json --fixture examples/test/empty.json
(cd examples/policies/risk && ../../../target/debug/codel execute -f ../../test/risk/risk-pricing/request.json --fixture ../../test/empty.json)
```

Validation checks the selected Registry alone.
Resolution follows imports. Compilation and execution also read the input
contract selected by `--input` (default `input-schema.yaml`). Facts and expected
JSON files default to `request.json` and `expected.json` under the root.
Record paths resolve from the working directory. Restrict access to records
and explanation output, which can include sensitive inputs and internal reasons.

Successful policy operations write JSON to stdout. Errors produce a nonzero exit status.

## Reuse a policy across shell calls

On Unix, `compile`, `execute` (default action mode), `test`, `explain`,
`replay` and `lint` start a local daemon on demand. It checks for edits
before each request and returns compilation errors if the edited policy
is invalid. Add `--with-revision` to identify the exact policy used.
Run these commands from the parent of the [generated starter policy](../../README.md#run-your-first-decision).

```sh
codel execute -p demo --with-revision
codel daemon status
codel daemon reload
codel daemon stop
codel execute -p demo --no-daemon
```

The 60-second deadline includes startup and reply. Startup has a five-second
budget, including time spent waiting for a stopping daemon to finish its
requests. A handoff timeout means the client has not sent the request.
A timeout after sending leaves the outcome unknown. State may still commit. The
client never resends a sent request. Inspect `daemon status` for worker
and queue capacity, active and queued requests, completions, errors,
rejections, expirations and failed replies.

Use `codel daemon start` to start it explicitly. Set `CODEL_NO_DAEMON=1`
to keep a script in single-process mode. See the
[local CLI daemon](../architecture.md#local-cli-daemon) for
cache keys, runtime reuse, limits and automatic shutdown.

## Check SQL schemas on demand

To inspect SQL, Redis, graph and HTTP endpoint declarations locally, run

```sh
codel catalog check --plan --resources examples/config/fraud/resources.yaml
```

The plan reports provider IDs, endpoint fields, variable names, logical
Feature sources, Lists, State stores and whether a provider only delivers Actions. A literal
endpoint has a null variable. The plan never resolves variables, prints
endpoint values, contacts providers or publishes a Catalog. It requires
an explicit file and cannot be combined with `--provider`.

Run `catalog check` against trusted resource configuration when configuring a deployment.
The CLI and SDK start without this probe. Refresh, compilation and fixture
tests remain offline.

```sh
codel catalog check
codel catalog check --resources examples/config/fraud/resources.yaml --provider scenario_sqlite
```

The first command reads `resources.yaml` from the [runtime home](#runtime-home-and-resource-catalog).
The second needs only the SQLite database at `CORINT_SCENARIO_DB`.
Use the provider ID from `resources.yaml`. No existing catalog or policy is
required.

The default check requires every SQL provider with feature sources or lists.
Use `--provider ID` when only one database is available. A successful report
lists `checked` SQL providers and `unverified` fields whose types cannot be
confirmed from metadata. An unknown ID, unset URL variable, missing table
or column, incompatible type, or failed connection returns a
nonzero exit status and a JSON diagnostic on stderr. See the
[SQL schema check](../runtime/connectors.md#check-sql-schemas) for type
compatibility and the limits of metadata checks.

## Runtime home and Resource Catalog

Resource configuration maps resource IDs to providers. The default filename is
`resources.yaml`. For live `execute` and `explain`, an explicit `--resources FILE` wins. Otherwise
policies with external reads or State use `resources.yaml` from the first
applicable root in this order.

1. `--home DIR`
2. `CODEL_HOME` (an absolute path)
3. `~/.corint/codel/`

An invalid or missing selected file fails the request. The CLI no longer
discovers a policy's sibling `resources.yaml`. To migrate, pass its path with
`--resources` or move it and any relative assets to a trusted runtime home.
Use only policies authorized to use that home's providers.
SQL queries and Redis lookups resolve URL variables on first use.
Unused query sources need no connection credentials. Facts-only
execution skips ambient configuration.

`--resources FILE` selects one resource file. The command and mode determine
how Codel uses it.

| Command or mode | Use of the resource file |
| --- | --- |
| `compile`, `lint`, `test` with fixtures, `replay` | Check contracts in memory without opening providers. |
| `execute` or `explain` with `--offline` or `--fixture` | Check contracts and evaluate with fixture replies or no providers. |
| `execute --action-mode SIMULATE` | Require the file for contract checks and routing. Return a plan without sending or writing a delivery journal. |
| Live `execute` or `explain` | Use configured providers. Evaluation can commit State. |
| `execute --action-mode DISPATCH`, `deliver-record`, `recover-actions` | Require both `--resources FILE` and `--journal PATH` for real delivery. |
| `reverify` | Call the configured model using recorded inputs. |

The operator runs `codel catalog init` once to create an empty `resources.yaml`
without overwriting an existing one. The JSON result gives the path in
`resources`. This is independent of `codel init`,
which creates a policy. Put each resource or Action destination's
[logical contract](../runtime/resources.md#logical-contracts) in its binding.
Rename existing `bindings.yaml` files to `resources.yaml` in place. Update any explicit paths.
See [Catalog migration](../runtime/catalog.md#migrate-resource-configuration-and-snapshots) for older snapshots.

For a standalone record, pass the configuration that produced its recorded
revision. A [Playground replay package](../guides/playground-export.md)
includes its frozen contracts and loads them automatically.

`catalog list`, `search`, `describe` and `export` read the current resource
configuration each time. Pass `--resources FILE` for one query, including
offline. Otherwise these commands use the runtime home. No command
automatically creates or refreshes a home Catalog file.
The `--resources` option reads a trusted `ResourceConfig` in YAML or JSON.
Passing the public JSON snapshot from `catalog export` fails with `E_BINDING`.

For a persistent source override, `catalog refresh --resources FILE` validates
the configuration and stores only its absolute path in the home's private
`.catalog-source.json`. Run `catalog refresh` without that option to select
the home's `resources.yaml` again. Live execution uses its own selection.

The exported snapshot groups inline signatures by logical ID.
For example, `catalog describe borrower_profiles` returns the body of
`feature_sources.borrower_profiles`. Read its keys in `lookup.keys`
and check the type and units in
`fields.<name>` or `value`. SQL fields can also specify `nullable`.
Use `catalog search` to find text in resource or field descriptions and
`catalog describe` to inspect the [published fields](../examples.md#domain-policies).

Check the device example directly and optionally export a portable snapshot.

```sh
resources=packages/codel-sdk-python/examples/runtime-home/config/resources.yaml
policy=packages/codel-sdk-python/examples/runtime-home/policy
codel catalog list --offline --resources "$resources"
codel catalog search "device" --offline --resources "$resources"
codel catalog describe flagged_devices --offline --resources "$resources"
codel compile --offline -p "$policy" --resources "$resources"
codel test --offline -p "$policy" --resources "$resources"
snapshot=$(mktemp -d)/snapshot.json
codel catalog export --offline --resources "$resources" --output "$snapshot"
```

Export prints JSON if you omit `--output` and refuses to overwrite files. See the
[complete example](../examples.md#one-policy-with-file-and-database-configuration)
and [catalog checks](../runtime/catalog.md#resource-catalog).
With `--resources`, `compile` and `test` return `catalog_revision` on
success. Missing or incompatible contracts fail with `E_BINDING` before
fixture execution. Offline checks cannot verify endpoint behavior.
Without `--resources`, compilation and fixture tests skip resource contract checks.

## Start a policy

The commands below use the CLI built from this checkout. If `codel init --help`
lists `--root` (release v0.1.1), use `codel init --root my-policy` and
`codel test --root my-policy`. The [first decision](../../README.md#run-your-first-decision)
walkthrough works with both versions.

```sh
codel init --policy ./my-policy
codel test --policy ./my-policy
```

The target directory must be new or empty. In an empty directory, run `codel init`. The generated Registry declares the language
version. `codel --version` (or `codel -V`) prints the CLI version and edition,
such as `codel-cli 0.1.6 (Standard)`. The edition reflects the compiled connectors
and matches `codel capabilities`. `codel version` adds the build ID, for example
`Codel CLI 0.1.6 (Standard, build 202612281200)`.

Scripts can read `codel version --json` for the release fields (`version`,
`build`, `date` and `changelog`) and a top-level `edition` of `standard`, `full`
or `custom`. The shared release file `version.json` is the same for all editions.

Build the standalone
CLI archive and checksum with `bash scripts/package.sh` from the repository root.

## Offline Playground

For bundled examples, `codel playground` starts with fresh local simulation.
Choose **Replay case** to use the recording, or pass `--offline` to disable
live simulation for the entire process. Local projects open offline by
default. Stop the local server with Ctrl+C.

```sh
codel playground
codel playground --examples --offline
codel playground -p demo
codel playground --repo examples
codel playground --port 0 --no-open
codel playground --export-examples my-lab
```

Without a source option, the CLI checks only the working directory. A single
Registry opens a policy. A repository needs both `policies/` and `config/`.
Ambiguous or incomplete projects produce errors. Otherwise the CLI loads the
bundled examples. Export requires a new or empty directory and
exits without starting a server. Use `--repo my-lab` to explore your copy.

The four source options are mutually exclusive. For a single policy,
`--entry` and `--input` name files under the policy root. Explicit `--resources`
and `--fixture` paths resolve from the calling directory. A policy uses the
same Registry, imports and input schema as the CLI. A repository reads
`config/<id>/resources.yaml`. The browser displays the original resource file
as read-only text, including comments and literal connection settings. Use
environment variable placeholders for secrets. The viewer leaves them unexpanded.
Exported examples carry only the public resource contracts inside
`test/<id>/cases.json` for offline use.

Put these optional files beside the Registry or under `test/<id>/` in a
repository.

- `cases.json` follows the [repository contract](#validate-a-repository).
  Give each example a unique ID of letters, digits, underscores or hyphens
  to associate `records/<id>.json`. Missing IDs get display positions.
  A record must replay against the exact policy, Catalog and request.
- Without a case inventory, use `request.json` and optional `expected.json`
  as objects or matching arrays. Add `fixtures.json` for offline replies and
  named variants. Without a request you can enter one in a blank editor.
  An absent expectation is never counted as a pass.

The server listens on 127.0.0.1. Port 3220 falls back to a free port when
busy. An explicit busy port fails. Use the private launch URL printed by
the CLI. Session credentials expire when the process exits. For local projects,
open **View policy** beside the scenario, then choose **Reload project**.
The server replaces the snapshot only after it validates the files.
Download drafts before reloading. The last 20 runs are available for up to
30 minutes within a 32 MiB server history limit.

The Registry selects the actual route. In replay, changing the request or policy uses
the recorded clock and matching calls in order. Missing or ambiguous evidence
stops the simulation. Each State example has its own initial observations.
Skipping an invalid recording explicitly runs without its responses and
leaves the result unverified. Offline mode never starts connectors, writes
State or delivers actions. A `fixtures.json` next to `cases.json` supplies
responses for unrecorded cases and fresh previews.

### Live Playground

The default library contains 80 local cases and 38 requiring Docker for
fresh results. **Run with Docker** starts the required services on demand.
If a built-in example needs an unavailable connector, **Upgrade to run**
opens a confirmation. The same prompt covers batch checks and local Kafka
delivery. After you confirm **Upgrade and run**, Playground downloads the
latest compatible stable Full archive for your OS and CPU from GitHub
Releases. A standalone installation updates in place and supports
`codel upgrade --rollback`. For a source build, Cargo, Homebrew or npm,
Playground installs Full separately at `~/.codel-full/bin/codel`. The
original command stays on Standard. Launch `~/.codel-full/bin/codel playground`
to use Full directly next time.

Playground verifies the release checksum, version, build and connector set.
For the same build, it also checks the archive digest embedded in packaged
Standard binaries. Before switching, it tests whether Full can restore the
current examples and history. If a newer build cannot resume this session,
Playground tries Full at the current version. A checksum failure stops the
upgrade. The backend restarts on the same loopback socket and restores saved runs.
The tab keeps edits and resumes the pending operation. Cancel to replay
without installing Full. Offline sessions and custom projects never
initiate an installation.
**Replay case** and **Replay all** use the recordings without Docker.
After edits, **Use recorded data** reuses the case's observations.
**Run history → Replay** uses the saved request, draft, time and resource
responses and checks that the decision matches. Expired entries must be
run again or replayed from an export. **Test delivery locally** verifies
actions against isolated HTTP and Kafka endpoints. The legacy
`--examples --live` command opens the same library. See the
[simulator guide](../guides/quickstart.md#codel-playground).

Trusted projects can use `codel playground --live --repo ./lab` with resource files
for each policy set, or `codel playground --live -p ./loan --resources ./resources.yaml`.
Only open trusted test configurations. A manual live run can read connected
services and commit State. Use a disposable store. Actions are planned by
default. Adding `--allow-delivery` enables the separate **Run and deliver**
button. Confirming it runs the policy again and can trigger real external
actions. The server never takes binding paths from the browser. Batch checks
and frozen previews do not send actions.

See [export and replay](../guides/playground-export.md) for downloads.

## Check a source directory

Use `check` to validate an entire directory or an in-progress set of sources.
It checks YAML and CDL files and follows references when a registry is present.
An optional `input-schema.yaml` enables input contract checks. The command
skips the root resource configuration and nested independent policy sets.
It rejects links and never runs a policy. Use `validate` to check only the
entry file or `compile` when you need a complete executable policy.

```sh
codel check --offline --policy examples/policies/risk
codel catalog project --offline < examples/config/risk/resources.yaml
```

The check report contains `valid`, `sources`, `references_checked`,
`input_schema_checked`, `execution_checked`, `revision` and `diagnostics`.
Read JSON from stdout on success and stderr on validation failure.
`catalog project` reads up to 4 MiB of trusted resource YAML on stdin and
prints only the public catalog. It leaves the runtime home unchanged and
opens no connectors.

## Validate a repository

Run these commands from the Codel checkout to check all policy sets, including
sets you have not selected for testing.

```sh
codel repo validate examples
codel repo list examples
```

A repository contains `config/`, a nonempty `policies/` and optionally `test/`.
Each `policies/<id>/` directory needs one Registry (`registry.yaml`,
`registry.yml` or `registry.cdl`) and `input-schema.yaml`. Use up to 64 ASCII
letters, digits, underscores or hyphens for the ID. Keep these trees free of
symbolic links. Place optional resource configuration in `config/<id>/resources.yaml` and
test groups in `test/<id>/cases.json`.

The Rust SDK exposes the same checks through `codel::PolicyRepository::open`
with the runtime feature enabled. Validation compiles each set and checks
each local `resources.yaml` offline. When `cases.json` includes
`resource_contracts`, validation also checks the frozen Catalog's version,
revision and compatibility with the policy. This check runs independently
of the local configuration, including in a Playground export that has no
resource file. The list command emits the validated paths
as JSON. Individual authoring commands still accept a policy directory.

## Run an offline provider example

`test` checks the baseline and named cases in `fixtures.json` next to the
selected Registry, including provider order, argument checks, decision
fields, expected errors and committed State values. Use `test --fixture <path>`
to select another suite. With no suite, `test` accepts a single request
or aligned arrays of requests and expectations. Each case uses the
[request number rules](../../spec/0.1/context.md) before rounding. A named
case can assert `"error": "E_INPUT_SCHEMA"` with `"calls": []` for an
invalid numeric override. This includes a valid JSON number outside the
decoder's finite range. Keep the [original rejection evidence](../sdk/rust.md)
when saving or comparing the case's Record.

```sh
p=examples/policies/fraud
data="$PWD/examples/test/fraud/transfer-verification"
codel test -p "$p" -f "$data/request.json" --expected "$data/expected.json" --fixture "$data/fixtures.json" --coverage
codel execute -p "$p" -f "$data/request.json" --fixture "$data/fixtures.json" --fixture-case "manual review"
codel explain -p "$p" -f "$data/request.json" --fixture "$data/fixtures.json" --record example-record.json
codel replay -p "$p" --record example-record.json
```

For `execute` and `explain`, select synthetic replies explicitly. Omitting
`--fixture-case` runs the baseline. A missing reply or an unknown case
fails the command. See the [fixture format](../examples.md#run-the-examples-locally).
Without `--fixture`, use `--offline` to prevent live reads and State commits.

## Preview Action delivery

Use `execute --action-mode SIMULATE --resources FILE` to
inspect an offline plan. The default `RETURN_ONLY` can still commit State.
Standalone `DISPATCH` creates a new execution on every invocation. Use
`action-status` or `recover-actions` with the saved `--execution-id` and journal
to inspect or resume it. A host can supply a stable `--request-id` for retries
of one logical request. Omit both IDs from `action-status` to list pending keys. See [Action delivery and recovery](../domains/actions/design.md#cli-and-sdk)
for `DISPATCH`, `action-status`, `recover-actions` and `abandon-action`.

## Review policy changes

Run these commands from a Codel checkout with a compiled CLI on PATH.

```sh
policy=examples/policies/risk
data="$PWD/examples/test/risk/risk-pricing"
codel fmt --policy "$policy" --check
codel fmt --resources examples/config/risk/resources.yaml --check
codel lint --policy "$policy"
codel test --policy "$policy" -f "$data/request.json" --expected "$data/expected.json" --coverage
codel diff --policy "$policy" --against ./candidate --facts requests.json
codel bench --policy "$policy" -f "$data/request.json" --iterations 10000
```

- `fmt --check` lists pending changes and exits nonzero without writing.
  `fmt` formats the policy and input contract. Add `--include-resources`
  to include a policy-local `resources.yaml`. To format just one
  file, use `fmt --resources FILE`.
- Review formatting changes before committing. The formatter quotes
  ambiguous YAML, rewrites logical guards in evaluation order and can
  rewrite array membership tests. It preserves comments, so quote
  `name: "Batch #1"` explicitly if the number belongs to the value.
  Editing policy sources changes their revision.
- `compile` and `lint` report [advisory checks](../guides/policy-authoring.md#advisory-checks).
  Review the source path, field and suggested replacement before applying a fix.
- `lint` includes compiler warnings, reports unreferenced Rules and simple unreachable
  rows, and outputs structured `analysis` (`conflicts`, `redundant`, `unreachable`,
  `gaps`, `dataflow`, and `summary`) over compiled expressions. Conflicts use value
  semantics (`provable_conflict`, `potential_conflict`, `equivalent`, `unknown`) so
  equivalent expressions (for example `12` and `${facts.term_months}` under
  `facts.term_months == 12`) are not reported as conflicts, and `unknown` findings do
  not block. `gaps` detects numeric boundary/range gaps, boolean gaps, and missing
  defaults. `dataflow` detects uninitialized reads, dead writes, overwrites, and
  variable cycles while respecting rule ordering, self-increments, and guards.
  The analyzer expands up to 64 disjunctive clauses. Cycle search considers paths of
  up to eight variables, starting at up to 32 variables per ruleset and visiting
  at most 16,384 edges. A `cycle_analysis_limited` warning indicates that the start
  or edge limit was reached. A clean report does not prove that no cycles exist.
  Warnings are advisory by default. Use `lint --strict` to fail on them.
- `test --coverage` and `coverage` count evaluated Rules, true/false Rule branches
  (`rule_branches`), and selected Registry, router, conclusion, decision and table
  rows across all cases. Missed targets are classified in `missed_classification`
  into `provably_unreachable` and `uncovered_uncertain` — uncovered targets are
  not assumed unreachable.
- `graph [RESOURCE]` prints the unified static dependency graph with direct dependencies,
  direct dependents, transitive dependencies, transitive impact, and `vars.*`
  read/write edges across rules, tables, rulesets, features, pipelines, and registry entries.
- `impact [RESOURCE]` and `impact --against DIR` use the same unified dependency graph
  (including `vars.*` chains and deleted resources). `impact --against DIR` reports added,
  removed and modified resources, input schema fields, `affected_vars`, `affected_rules`,
  `affected_rulesets`, `affected_pipelines`, and `affected_registries`. `verify-changes`
  also shares this unified `possible_consumers` and `impact_analysis`.
- `generate-cases` extracts thresholds, enum members, adjacent values, nested
  field conditions, multi-field combinatorial pairs (`AND`/`OR`/`NOT` and writer/reader
  combinations), missing/null optional fields, and coverage-guided reverse-solved
  branches (prioritizing `--against DIR` when provided), deduplicates against
  `--exclude`, and caps output with `--limit`.
- `counterexamples` generates executable, verified counterexamples for write/shadow
  conflicts, `--constraints` assertion violations, structural gaps, and `--against DIR`
  behavior changes. When a policy requires external resources, items are marked
  unverified (`requires_resources`) rather than fabricating evidence.
- `diff` uses identical facts and evaluation time for both roots. Use one
  request object or an array of objects in the baseline root. A change
  to any decision field counts, even with an unchanged outcome. The report
  includes aggregate transitions and the first 100 changed indices and
  field names. Evaluation failures stop the command in request mode.
  Use [Record comparisons](agent-tools.md#offline-workflow) for external
  calls and effect checks.
- `bench` runs one warmup and reports P50, P95 and P99 in nanoseconds for
  repeated executions of a single request. Compilation, input cloning and
  result comparison are outside the timer. Use a release binary.

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-31 | Document structured `lint` analysis (value-semantic conflicts, `gaps`, `dataflow`), `coverage`, unified `graph`/`impact`, combinatorial `generate-cases`, and `counterexamples`. |
| 2026-12-27 | Document offline Playground startup, project discovery and recording checks. |
| 2026-12-23 | Use one command group for plugin management and policy execution. |
| 2026-12-22 | Explain standalone ownership, directory checks and catalog projection. |
| 2026-12-22 | Document the Corint prefix, directory overrides and migration. |
| 2026-12-23 | Document standalone plugin management. |
| 2026-12-22 | Link to local adapter installation and package verification. |
| 2026-12-22 | Use the generated starter policy for daemon commands. |
| 2026-12-20 | Explain how to inspect endpoint declarations offline. |
| 2026-12-19 | Consolidate installation, authoring and runtime commands. |
