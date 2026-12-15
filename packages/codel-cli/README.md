# Codel CLI

## Installation

See the [three installation methods](../../README.md#install-the-cli).
For a specific release, pass its product version to the installer or npm.

```sh
curl -fsSL https://raw.githubusercontent.com/corintai/Codel/main/scripts/install.sh | bash -s -- --version 0.1.0
# Or use npm
npm install -g @corint/codel-cli@0.1.0
```

To inspect the installer before running it or choose a different directory,
download it first.

```sh
curl -fsSL https://raw.githubusercontent.com/corintai/Codel/main/scripts/install.sh -o install.sh
less install.sh
CODEL_INSTALL_DIR="$HOME/bin" bash install.sh
```

| Method | Upgrade | Remove |
|---|---|---|
| curl | Run the installer again without `--version` | Remove `codel` from the chosen directory (default `~/.local/bin`) |
| Homebrew | `brew update && brew upgrade corintai/tap/codel` | `brew uninstall corintai/tap/codel` |
| npm | `npm install -g @corint/codel-cli@latest` | `npm uninstall -g @corint/codel-cli` |

Run `command -v codel` to check which installation your shell uses.
The Bash installer leaves your shell profiles unchanged.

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

The CLI uses `Unbound` for new evaluations. Use the SDK to supply external
resources or test State changes. Replay works from the recorded observations.
Successful commands write JSON to stdout. Errors produce a nonzero exit status.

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
