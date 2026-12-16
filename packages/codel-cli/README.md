# Codel CLI

## Installation

See the [three installation methods](../../README.md#install-the-cli).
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
CODEL_INSTALL_DIR="$HOME/bin" bash install.sh
```

Use these manual upgrade commands if your CLI predates `codel upgrade`
(including the original 0.1.0 release).

| Method | Manual upgrade | Remove |
|---|---|---|
| curl | Run the installer again without `--version` | Remove `codel` from the chosen directory (default `~/.local/bin`) |
| Homebrew | `brew update && brew upgrade corintai/tap/codel` | `brew uninstall corintai/tap/codel` |
| npm | `npm install -g @corint/codel-cli@latest` | `npm uninstall -g @corint/codel-cli` |
| Cargo (from an updated checkout) | `cargo install --locked --path packages/codel-cli --force` | `cargo uninstall codel-cli` |

Run `command -v codel` to check which installation your shell uses.
The Bash installer leaves your shell profiles unchanged.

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
codel upgrade --rollback          # Restore the previous standalone binary offline
```

The CLI uses `curl` to fetch `version.json` from GitHub Releases. By default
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
the bundled pricing example to exercise the same [SDK](../codel-sdk-rust/README.md)
as an embedded application.

```sh
policy=examples/risk/risk-pricing
target/debug/codel validate --policy "$policy"
target/debug/codel resolve --policy "$policy"
target/debug/codel compile --policy "$policy"
target/debug/codel execute --policy "$policy" --facts request.json
target/debug/codel test --policy "$policy" --expected expected.json
target/debug/codel explain --policy "$policy" --as-of 1767225600 --record /tmp/codel-record.json
target/debug/codel replay --policy "$policy" --record /tmp/codel-record.json
```

`--policy DIR` (`-p DIR`) selects a single policy directory. Omit it to use the
current working directory. Codel looks for exactly one of `registry.yaml`,
`registry.yml` and `registry.cdl` there. It does not search child directories.
Use `--entry` to select a specific Registry file.

`--facts FILE` (`-f FILE`) accepts an absolute path or a path relative to the
selected directory. These commands run the same request from a checkout.

```sh
target/debug/codel execute -p examples/risk/risk-pricing -f request.json
(cd examples/risk/risk-pricing && ../../../target/debug/codel execute)
```

Validation checks the selected Registry alone.
Resolution follows imports. Compilation and execution also read the input
contract selected by `--input` (default `input-schema.yaml`). Facts and expected
JSON files default to `request.json` and `expected.json` under the root.
Record paths resolve from the working directory. Restrict access to records
and explanation output, which can include sensitive inputs and internal reasons.

`codel execute --policy ./policy` and `codel explain --policy ./policy` load
[bindings.yaml](../codel-runtime/README.md#trusted-bindings) from the policy
root if present. Run these commands only on trusted repositories. An explicit
`--bindings` file takes precedence and resolves from the working directory.
Without either file execution uses `Unbound`. Fixture simulations, compilation
and replay do not open live connections.
Replay works from the recorded observations.
Successful policy operations write JSON to stdout. Errors produce a nonzero exit status.

## Start a policy

```sh
codel init --policy ./my-policy
codel test --policy ./my-policy
```

The target directory must be new or empty. In an empty directory, run `codel init`. The generated Registry declares the language
version. `codel --version` prints the implementation version. Use `codel version`
for the build ID and `codel version --json` for metadata including the changelog.
Build the standalone
CLI archive and checksum with `bash scripts/package.sh` from the repository root.

## Review policy changes

Run these commands from a Codel checkout with a compiled CLI on PATH.

```sh
policy=examples/risk/risk-pricing
codel fmt --policy "$policy" --check
codel lint --policy "$policy"
codel test --policy "$policy" --coverage
codel diff --policy "$policy" --against ./candidate --facts requests.json
codel bench --policy "$policy" --iterations 10000
```

- `codel format --policy "$policy"` (also `codel fmt`) updates the linked
  sources, input contract and the policy root's `bindings.yaml` when present.
  Write the `provider` list in `bindings.yaml` with `- id:` entries. Migrate
  old keys before formatting. See the [naming guide](../../docs/guides/policy-authoring.md#naming-declarations-and-collections)
  for `operation`, `step`, `route` and `row`.
  The formatter leaves one blank line between providers without resolving environment
  variables or opening connections. Add `--check` to list files that would
  change and exit nonzero without writing. The formatter uses two-space indentation
  and separates sections throughout the policy with one blank line. Registry
  routes, Rules, Pipeline steps, decision and table rows, Service operations,
  Features, Feature groups, Lists, Services, Models, Graphs and States each get
  their own block. Adjacent `id`, `name` and `description` fields stay together.
  The formatter preserves field order and omits no supplied metadata.
  Each Rule, Model, Graph and Service operation keeps its fields together.
  The formatter puts one blank line between declarations of the same kind.
  It expands `ruleset.rules` to one ID per line in evaluation order without
  inserting blank lines between IDs. Import lists retain their original style.
  Inline declarations and mappings such as `by`, `window`, `response.fields`, `response.mapping`, `results`
  and `set` expand while other short scalar lists stay inline. Layout changes
  preserve parsed YAML values. For single-line conditions, the formatter
  also rewrites `"admin" in facts.roles` as `facts.roles contains "admin"`
  when the contract declares an array. It maps `not in` and `not_in` to
  `not contains` and keeps YAML quotes when required. It verifies the
  rewritten expression tree, leaving field-to-field comparisons, literal
  sets, named Lists and Feature filters in their original order. Changes to policy
  sources affect the revision. Formatting only `bindings.yaml` leaves the
  compiled policy revision unchanged.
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
codel diff --policy ./baseline --against ./candidate --records ./history --report ./impact.json
codel explain --policy ./baseline --facts request.json --as-of 1767225600 --fixture ./observations.json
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

### Model verification and candidate checks

```sh
codel explain --policy baseline --bindings bindings.json --profile --record decision.json
codel replay --policy baseline --record decision.json
codel reverify --policy baseline --record decision.json --bindings bindings.json --atol 0.000001
codel diff --policy baseline --against candidate --records history --target-bindings next.json --gate --report comparison.json
```

Use `--profile` only where sensitive operand values can be shown. The CLI
prints condition details, timing and metrics separately from the saved record.
Replay stays offline. Reverification requires the evidence from a runtime
record and makes live predictions using recorded inputs. Both `--atol` and
`--rtol` default to zero.

For a historical diff, optionally add a top-level feedback object to each
journal record. Keep the original record in the trusted journal.

```json
{"feedback":{"decision_id":"purchase-17","expected_outcome":"REVIEW"}}
```

Each supplied ID must be unique across the run. The report separates
unlabelled and incomparable records from directly comparable feedback.
The compatibility section flags changes to the input schema and required
resources for review. Use `--target-bindings` for actual candidate binding
validation, including any HTTP activation cases. The comparison itself uses
recorded observations. With `--gate`, errors, incomparable cases and changes
from a correct to an incorrect labelled decision cause a nonzero exit. An
unlabelled decision change alone does not fail the gate.
