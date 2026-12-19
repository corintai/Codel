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

```sh
codel execute -p demo --with-revision
codel daemon status
codel daemon reload
codel daemon stop
codel execute -p demo --no-daemon
```

Use `codel daemon start` to start it explicitly. Set `CODEL_NO_DAEMON=1`
to keep a script in single-process mode. See the
[local CLI daemon](../../docs/architecture.md#local-cli-daemon) for
cache keys, runtime reuse, limits and automatic shutdown.

## Check SQL schemas on demand

Run `catalog check` against trusted Resource Bindings when configuring a deployment.
The CLI and SDK start without this probe. Refresh, compilation and fixture
tests remain offline.

```sh
codel catalog check
codel catalog check --bindings examples/config/fraud/bindings.yaml --provider scenario_sqlite
```

The first command reads `bindings.yaml` from the [runtime home](#runtime-home-and-resource-catalog).
The second needs only the SQLite database at `CORINT_SCENARIO_DB`.
Use the provider ID from `bindings.yaml`. No existing catalog or policy is
required. The command leaves `catalog.json` unchanged.

The default check requires every SQL provider with feature sources or lists.
Use `--provider ID` when only one database is available. A successful report
lists `checked` SQL providers and `unverified` fields whose types cannot be
confirmed from metadata. An unknown ID, unset URL variable, missing table
or column, incompatible type, or failed connection returns a
nonzero exit status and a JSON diagnostic on stderr. See the
[SQL schema check](../codel-runtime/README.md#check-sql-schemas) for type
compatibility and the limits of metadata checks.

## Runtime home and Resource Catalog

Resource Bindings map resource IDs to providers. The default filename is
`bindings.yaml`. For live `execute` and `explain`, an explicit `--bindings FILE` wins. Otherwise
policies with external reads or State use `bindings.yaml` from the first
applicable root in this order.

1. `--home DIR`
2. `CODEL_HOME` (an absolute path)
3. `~/.corint/codel/`

An invalid or missing selected file fails the request. The CLI no longer
discovers a policy's sibling `bindings.yaml`. To migrate, pass its path with
`--bindings` or move it and any relative assets to a trusted runtime home.
Use only policies authorized to use that home's providers.
SQL Feature and List queries resolve each provider's URL on first use.
An unused SQL query source needs no connection credentials. Facts-only
execution skips ambient bindings. Action simulation, dispatch and recovery
still require explicit binding paths. Fixtures, compilation and replay
never open live connections.

The operator runs `codel catalog init` once to create an empty bindings file
without overwriting an existing one. This is independent of `codel init`,
which creates a policy. Put each resource or Action destination's
[logical contract](../codel-runtime/README.md#logical-contracts) in its binding.
Resource Catalog v12 publishes one `timestamp` per aggregate or temporal
source. Move the time field to the logical source in Bindings, remove
policy time selectors and re-export frozen snapshots. Each List publishes
one `match_type`. Reference Lists directly in conditions.
Call Models and Graphs in Pipeline steps. Use `to` on a delivery intent
and keep declarations only for parameterized return intents. The
`test --catalog` command checks the signatures and uses their logical
types and List matching modes without opening connectors.

`catalog list`, `search`, `describe` and `export` derive the current catalog
from trusted bindings without opening connections. They create or atomically
replace the runtime home's `catalog.json` if it is missing, invalid, from an
older schema or has a different public revision. A credential-only change
leaves the file untouched. Missing or invalid bindings fail the command and
leave the previous snapshot intact.

`catalog refresh --bindings FILE` records the absolute source path in the
home's private `.catalog-source.json` for subsequent catalog reads. Run
`catalog refresh` without that option to switch back to the home's
`bindings.yaml`. Live execution always uses its own bindings selection.

The exported snapshot groups inline signatures by logical ID.
For example, `catalog describe borrower_profiles` returns the body of
`feature_sources.borrower_profiles`. Read its keys in `lookup.keys`
and check the type and units in
`fields.<name>` or `value`. SQL fields can also specify `nullable`.
Use `catalog search` to find text in resource or field descriptions and
`catalog describe` to inspect the [published fields](../../docs/examples.md#domain-policies).

For the device example, create a temporary catalog from the supplied bindings.

```sh
home=$(mktemp -d)
codel catalog refresh --home "$home" --bindings packages/codel-sdk-python/examples/runtime-home/config/bindings.yaml
codel catalog list --home "$home"
codel catalog search "device" --home "$home"
codel catalog describe flagged_devices --home "$home"
codel catalog export --home "$home" --output "$home/snapshot.json"
codel compile -p packages/codel-sdk-python/examples/runtime-home/policy --catalog "$home/snapshot.json"
codel test -p packages/codel-sdk-python/examples/runtime-home/policy --catalog "$home/snapshot.json"
```

When `--catalog FILE` names the active runtime home's `catalog.json`, both
`compile` and `test` refresh it on demand, including in daemon mode.
Other files are frozen snapshots and can be checked offline. Export prints JSON
if you omit `--output` and refuses to overwrite files. See the
[complete example](../../docs/examples.md#one-policy-with-file-and-database-bindings)
and [catalog checks](../codel-runtime/README.md#resource-catalog).
Both `compile --catalog` and `test --catalog` return `catalog_revision` on
success. Missing or incompatible contracts fail with `E_BINDING` before
fixture execution. Offline checks cannot verify endpoint behavior.
Without `--catalog`, compilation and fixture tests work without a runtime home.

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

## Run an offline provider example

`test` checks the baseline and named cases in `fixtures.json` next to the
selected Registry, including provider order, argument checks, decision
fields, expected errors and committed State values. Use `test --fixture <path>`
to select another suite. With no suite, `test` accepts a single request
or aligned arrays of requests and expectations.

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
fails the command. See the [fixture format](../../docs/examples.md#run-the-examples-locally).
An execution without `--fixture` follows normal runtime binding rules.

## Preview Action delivery

Use `execute --action-mode SIMULATE` with the trusted delivery bindings to
inspect an offline plan. The default `RETURN_ONLY` can still commit State.
See [Action delivery and recovery](../../docs/domains/actions/design.md#cli-and-sdk)
for `DISPATCH`, `action-status` and `recover-actions`.

## Review policy changes

Run these commands from a Codel checkout with a compiled CLI on PATH.

```sh
policy=examples/policies/risk
data="$PWD/examples/test/risk/risk-pricing"
codel fmt --policy "$policy" --check
codel fmt --bindings examples/config/risk/bindings.yaml --check
codel lint --policy "$policy"
codel test --policy "$policy" -f "$data/request.json" --expected "$data/expected.json" --coverage
codel diff --policy "$policy" --against ./candidate --facts requests.json
codel bench --policy "$policy" -f "$data/request.json" --iterations 10000
```

- `codel fmt --catalog ./catalog.yaml` and `codel fmt --bindings ./bindings.yaml`
  each format a single YAML file. Add `--check` to report required changes
  without writing. Relative paths start at `--policy` or the current directory.
  Neither command needs a Registry, environment variables or a provider connection.
  Resource Catalog YAML starts with `schema_version` followed immediately by `revision`.
  One blank line separates the header from the first group, adjacent resource
  groups and sibling resources within each group. Fields within a resource stay
  together. Resource Catalog and Resource Bindings both use double quotes
  for `description` strings.
- `codel format --policy "$policy"` (also `codel fmt`) updates the linked
  sources, input contract and any local `catalog.yaml` or `catalog.yml` beside
  the Registry. Operators can add `--include-bindings` to format
  a legacy `bindings.yaml` at the policy root explicitly. The formatter never
  follows the runtime home or rewrites its `catalog.json`.
  Write the `provider` list in `bindings.yaml` with `- id:` entries. Migrate
  old keys before formatting. See the [naming guide](../../docs/guides/policy-authoring.md#naming-declarations-and-collections)
  for `step`, `route` and Table `rows`.
  The formatter leaves one blank line between providers without resolving environment
  variables or opening connections. Add `--check` to list files that would
  change and exit nonzero without writing. The formatter uses two-space indentation
  and separates sections throughout the policy with one blank line. Registry
  routes, Rules, Pipeline steps, decision rows,
  Features, Feature groups, Lists, Models, Graphs and States each get
  their own block. Adjacent `id`, `name` and `description` fields stay together.
  In a Ruleset, the formatter places `mode` immediately after `name`, or
  after `id` if `name` is absent. It preserves all other field order and metadata.
  In a Table, keep `inputs` and `outputs` together. The formatter separates
  the `rows` matrix and the `default` mapping into their own sections.
  Each Rule, Model and Graph keeps its fields together.
  The formatter puts one blank line between declarations of the same kind.
  It expands `ruleset.rules` to one ID per line in evaluation order without
  inserting blank lines between IDs. Import lists retain their original style.
  Inline declarations and mappings such as `where`, `window`, `results`
  and `set` expand while other short scalar lists stay inline. Layout changes
  preserve parsed YAML values.
  Before resolving imports, `fmt` can repair single-line YAML conflicts
  such as `- [>= 700, *, REVIEW]` by writing `- [">= 700", "*", REVIEW]`.
  It double-quotes the whole string and escapes embedded quotes and
  backslashes. It keeps trailing comments and block text intact. Review
  ambiguous comments yourself. For example, write `name: "Batch #1"`
  if the number belongs to the name.
  In single-line guards, the formatter rewrites
  `&&`, `||` and unary `!` as ordered `all`, `any` and `not` groups.
  It preserves precedence and short-circuit order. Logical operators inside
  comparison operands and block scalars remain for review. Literal text
  and the inequality operator `!=` retain their meaning.
  The formatter also rewrites `"admin" in facts.roles` as `facts.roles contains "admin"`
  when the contract declares an array. It maps `not in` and `not_in` to
  `not contains` and keeps YAML quotes when required. It verifies the
  rewritten expression tree, leaving field-to-field comparisons, literal
  sets, named Lists and Feature filters in their original order. Changes to policy
  sources affect the revision. Formatting only `bindings.yaml` leaves the
  compiled policy revision unchanged.
- `compile` and `lint` report `prefer_double_quotes` for single-quoted
  values that protect special YAML characters. The warning includes
  `source`, one-based `line` and `column`, and a quoted YAML `suggestion`.
  Invalid YAML still fails validation. For recoverable punctuation errors
  the diagnostic identifies the first affected value and recommends
  `codel fmt`. Neither command edits files.
- `compile` reports `prefer_all` for `&&`, `prefer_any` for `||` and `prefer_not`
  for unary `!` in conditions. A mixed expression gets one entry in `warnings`
  for the whole expression. Unary negation takes priority, followed by the
  outer logical operator.
  Redundant negations get a single `double_negation` warning instead.
  The command still succeeds and leaves source files untouched. Warnings
  identify the `source` file and logical `field` path. When a safe replacement
  is available, `suggestion` contains the whole condition as a string or
  group. See the [authoring example](../../docs/guides/policy-authoring.md#advisory-checks).
- `lint` includes compiler warnings and reports unreferenced Rules and simple unreachable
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

## Backtest independent Records

Use `backtest` for a complete per-request comparison. Point `--baseline`
at the original policy and `--policy` at the candidate. Each JSONL line
requires `schema_version: 1`, `kind: "record"`, a unique nonblank string
`id` and the complete original Codel `record`. Preserve numeric types.
Split datasets by original policy revision.

Run this example from a checkout with a freshly built CLI. It uses one
fixture and compares the policy with itself. Expect one unchanged decision.

```sh
p=examples/policies/fraud
data="$PWD/examples/test/fraud/transfer-verification"
work=$(mktemp -d)
target/debug/codel explain -p "$p" -f "$data/request.json" --fixture "$data/fixtures.json" \
  --fixture-case "manual review" --record "$work/record.json" >/dev/null
python3 - "$work/record.json" > "$work/records.jsonl" <<'PY'
import json, sys
with open(sys.argv[1]) as saved:
    print(json.dumps(dict(schema_version=1, kind="record", id="tx-1", record=json.load(saved))))
PY
target/debug/codel backtest --policy "$p" --baseline "$p" \
  --dataset "$work/records.jsonl" --mode independent \
  --output "$work/results" --progress jsonl
cat "$work/results/summary.json"
```

Use a new output directory under an existing parent. The command validates
and spools the dataset privately, verifies each baseline by strict replay,
then compares the candidate on that request's frozen inputs. It never
loads bindings, dispatches Actions or writes production State. A missing
call or ambiguous reply excludes the pair even if the policy has a fallback.
Replay alone cannot prove that a Record came from production.

On exit 0, read the manifest path from stdout. Verify the five file hashes
in `manifest.json` and check `summary.json` for exclusions before using
`decisions.jsonl`, `errors.jsonl`, `transitions.json` and `coverage.json`.
Protect the files as sensitive data. Optional progress and failure events
go to stderr. Exit 1 reports a run failure, 2 invalid arguments and 130
cancellation. Failures before publication leave the destination untouched.
See the [result contract](../../docs/domains/backtesting/design.md#result-files).

### Supplement candidate reads

If a new branch needs data absent from a Record, prepare a separate
[version 1 supplement](../../docs/domains/backtesting/design.md#p2-a-supplemented-records)
with the [SDK adapter](../codel-sdk-rust/README.md#supplemented-records).
Freeze the evidence first, then run the comparison offline.

```sh
codel backtest --baseline ./original --policy ./candidate \
  --dataset ./records.jsonl --supplement ./supplement.jsonl \
  --workers 4 --output ./results --progress jsonl
```

Match rows by exact request ID. A sparse file may omit IDs and use any
row order. Keep observations within a row in call order. The original
Record has priority, including observed failures. Only the candidate can
consume extra read-only replies. A missing read excludes a pair only if
execution reaches it. Never patch request facts, State or commits.

Use `--workers` from 1 to 64 (default 1). Output follows Record order.
Mocks require `--allow-mock`. Any supplied mock marks the entire run
`synthetic_mixed`, even when unused. Inspect `summary.json` under
`supplement_usage` for actual usage and `candidate.evidence_used` in
`decisions.jsonl` for the ordered sources of each candidate decision.

## Backtest independent Events

Use an Event when you have the original request or a reconstruction of
it. Supply one JSON object per line with a unique ID, Unix time in seconds,
facts and frozen observations. Run this example from the workspace root
with a fresh output path.

```sh
work=$(mktemp -d)
printf '%s\n' '{"schema_version":1,"kind":"event","id":"q24","as_of":1767225600,"facts":{"operation":"credit.rate","grade":"B","term_months":24},"observations":[]}' > "$work/events.jsonl"
target/debug/codel backtest --policy examples/policies/risk \
  --dataset "$work/events.jsonl" --workers 4 --output "$work/results" --progress jsonl
```

Add `--baseline DIR` to simulate both policies on each request. Omit it
for candidate decisions and coverage alone. Each side starts fresh at
the row time. The default input check is strict. Use `--project-facts` to
select each policy's declared fields before validation. Missing required
fields still cause a per-side error.

Prepare [frozen observations](../codel-sdk-rust/README.md#independent-events)
for external calls, State reads and commits. A reached gap gives `missing`.
The runner never calls live providers or carries writes to another row.
Mocks require `--allow-mock`. Inspect each side's `input_fields` and
`evidence_used` in [the results](../../docs/domains/backtesting/design.md#p2-b-event-results).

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

For `execute` and `explain`, `--fixture` also accepts the JSON `observations` array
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

For [Action delivery](../../docs/domains/actions/design.md#request-identity),
supply `--request-id` to `execute --action-mode DISPATCH` and reuse the value
with `action-status` and `recover-actions`. Omitting it on `action-status`
lists all pending requests. A new ID starts a distinct execution.

For a historical diff, optionally add a top-level feedback object to each
journal record. Keep the original record in the trusted journal.

```json
{"feedback":{"request_id":"purchase-17","expected_outcome":"REVIEW"}}
```

Use the original request ID from the journal. Each supplied ID must be unique across the run. The report separates
unlabelled and incomparable records from directly comparable feedback.
The compatibility section flags changes to the input schema and required
resources for review. Use `--target-bindings` for actual candidate binding
validation, including any HTTP activation cases. The comparison itself uses
recorded observations. With `--gate`, errors, incomparable cases and changes
from a correct to an incorrect labelled decision cause a nonzero exit. An
unlabelled decision change alone does not fail the gate.
