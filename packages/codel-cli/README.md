# Codel CLI

## Installation

See the [three installation methods](../../README.md#install-the-cli).
For a specific release, pass its product version to the installer or npm.

```sh
curl -fsSL https://corint.ai/codel/install | bash -s -- --version 0.1.0
# Or use npm
npm install -g @corint/codel-cli@0.1.0
```

To inspect the installer before running it or choose a different directory,
download it first.

```sh
curl -fsSL https://corint.ai/codel/install -o install.sh
less install.sh
CODEL_INSTALL_DIR="$HOME/bin" bash install.sh
```

Use these manual upgrade commands if your CLI predates `codel upgrade`
(including the original 0.1.0 release).

| Method | Manual upgrade | Remove |
|---|---|---|
| curl | Run the installer again without `--version` | Remove `codel` from the chosen directory (default `~/.local/bin`) |
| Homebrew | `brew update && brew upgrade corintai/tap/codel` | `brew uninstall corintai/tap/codel` |
| npm | `npm install -g @corint/codel-cli@latest` | `npm uninstall -g @corint/codel-cli` |

Run `command -v codel` to check which installation your shell uses.
The Bash installer leaves your shell profiles unchanged.

## Upgrade

```sh
codel upgrade --check        # Compare builds without installing
codel upgrade                # Show the changelog and ask for confirmation
codel upgrade --version X.Y.Z # Select an exact stable release, even an older one
codel upgrade --rollback     # Restore the previous standalone binary offline
```

The CLI uses `curl` to fetch `version.json` from GitHub Releases. By default
it installs only a newer integer build. Use `--version` with a product version
such as `0.1.0`, optionally prefixed with `v`. Press Enter to cancel a change.

| Installation | What happens after confirmation |
|---|---|
| Standalone (curl or archive) | The embedded Bash installer verifies SHA-256. The CLI verifies the version and build, saves the current executable in `.codel.rollback/` beside `codel`, then atomically replaces it. Rollback verifies and consumes this backup. |
| Homebrew | Runs `brew update` and `brew upgrade corintai/tap/codel`. Only the latest formula is available. |
| Global npm | Installs the selected `@corint/codel-cli` version with optional dependencies enabled. Manage project-local packages in their project. |
| Cargo or source build | Shows rebuild instructions. From an updated checkout, run `cargo install --locked --path packages/codel-cli --force`. |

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
the bundled pricing example to exercise the same [SDK](../codel-sdk-rust/README.md)
as an embedded application.

```sh
root=examples/risk/risk-pricing
target/debug/codel validate --root "$root"
target/debug/codel resolve --root "$root"
target/debug/codel compile --root "$root"
target/debug/codel execute --root "$root" --facts request.json
target/debug/codel test --root "$root" --expected expected.json
target/debug/codel explain --root "$root" --as-of 1767225600 --record /tmp/codel-record.json
target/debug/codel replay --root "$root" --record /tmp/codel-record.json
```

`--entry` defaults to `registry.yaml`. Validation checks that source alone.
Resolution follows imports. Compilation and execution also read the input
contract selected by `--input` (default `input-schema.yaml`). Facts and expected
JSON files default to `request.json` and `expected.json` under the root.
Record paths resolve from the working directory. Restrict access to records
and explanation output, which can include sensitive inputs and internal reasons.

The CLI uses `Unbound` by default for new evaluations. Use the SDK to supply external
resources or test State changes. Replay works from the recorded observations.
Successful policy operations write JSON to stdout. Errors produce a nonzero exit status.

## Start a policy

```sh
codel init --root ./my-policy
codel test --root ./my-policy
```

The target directory must be new. The generated Registry declares the language
version. `codel --version` prints the implementation version. Use `codel version`
for the build ID and `codel version --json` for metadata including the changelog.
Build the standalone
CLI archive and checksum with `bash scripts/package.sh` from the repository root.

## Review policy changes

Run these commands from a Codel checkout with a compiled CLI on PATH.

```sh
root=examples/risk/risk-pricing
codel fmt --root "$root" --check
codel lint --root "$root"
codel test --root "$root" --coverage
codel diff --root "$root" --against ./candidate --facts requests.json
codel bench --root "$root" --iterations 10000
```

- `fmt --check` exits nonzero when formatting would change a file. Omit
  `--check` to update the linked sources and input contract. The formatter
  preserves comments and scalar styles. It attempts two-space indentation,
  normalizes whitespace and verifies parsed document equality before each
  file replacement. Review changes before releasing a new revision.
- `lint` compiles first and reports unreferenced Rules and simple unreachable
  rows such as a repeated condition or a row after a literal true guard.
  Warnings are advisory. More complex Boolean implications can go undetected.
- `test` accepts a single request and expectation or two nonempty, aligned
  JSON arrays. `--coverage` counts evaluated Rules, executed steps and
  selected Registry, router, conclusion and decision rows across all cases.
  Missed row indices start at zero. A false Rule still counts as evaluated.
- `diff` uses identical facts and evaluation time for both roots. Use one
  request object or an array of objects in the baseline root. A change
  to any decision field counts, even with an unchanged outcome. The report
  includes aggregate transitions and the first 100 changed indices and
  field names. Evaluation failures stop the command. Use the SDK and
  controlled providers for comparisons involving external calls.
- `bench` runs one warmup and reports P50, P95 and P99 in nanoseconds for
  repeated executions of a single request. Compilation, input cloning and
  result comparison are outside the timer. Use a release binary.

## Compare historical records offline

```sh
codel diff --root ./baseline --against ./candidate --records ./history --report ./impact.json
codel explain --root ./baseline --facts request.json --as-of 1767225600 --fixture ./observations.json
```

Use a single Record, a nonempty JSON array or a directory of JSON files
in filename order. Each baseline must pass strict replay. The candidate
uses the original facts, time and limits. Each requested observation must
match an unused recorded call in order, including its declaration and
parameters. Unneeded observations may be skipped. A new or changed call
is incomparable, even if it could otherwise fall back. Commits are matched
as data. Neither operation contacts providers or persists State.

Inspect `comparable`, `incomparable`, `missing` and `errors` before interpreting
transitions. Only successful pairs contribute to distributions. The report
includes reason and action counts, changed response fields and up to 100
changed indices. A successful command can include incomparable rows. An
invalid baseline stops the command. Protect reports like internal records.
Use a new report path outside the history directory. The CLI refuses overwrites.

For `execute` and `explain`, `--fixture` reads the JSON `observations` array
from a trusted record. Supply its exact `--as-of` time. Paths for fixtures,
records and reports are relative to the working directory. To detect shadowed
numeric thresholds, use `lint`. It compares simple bounds on the same field
and preserves strict versus inclusive endpoints.
