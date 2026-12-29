# Developing a Codel policy plugin

[Run the example](#run-the-example) · [Map DRL to Codel](#map-drl-to-codel) · [Export an edit](#export-an-edited-policy) · [Package a plugin](#package-a-plugin) · [Protocol 1](#protocol-1) · [Operator guide](../cli/plugins.md)

A policy plugin is a local executable. The CLI selects a registered version,
checks its files, starts a process and validates the output. The plugin
understands the source system and defines which changes it can represent.
This example imports a DRL file and exports an edited copy for review.
It never publishes a change to a live system.

## Run the example

From the Codel repository root, use Bash, Python 3.9+ and Rust with Cargo
on macOS or Linux. The [demo](../../examples/plugins/drools/demo.sh)
uses only the Python standard library to read the DRL text. It needs no
running Drools service, JVM, database or network connection for conversion.

```sh
cargo build --locked -p codel-cli
export PATH="$PWD/target/debug:$PATH"
bash examples/plugins/drools/demo.sh
```

The script creates `drools-demo/` and refuses to reuse an existing directory.
For a second run, pass another new directory as its first argument.
It sets `CORINT_INSTALL_PREFIX` only inside the script. It imports the DRL,
edits a copy of the Codel policy, exports and verifies the new DRL, then
re-imports it. See the [output directories](../cli/plugins.md#try-the-drools-example).
These are the files in the initial `drools-demo/original/` package.

| File | What to check |
| --- | --- |
| `.codel/imports/drools-purchase/snapshot/purchase.drl` | Exact input bytes |
| `.codel/imports/drools-purchase/source-map.json` | Which DRL rule produced each decision branch |
| `policies/drools-purchase/registry.yaml` | Generated registry and purchase pipeline |
| `policies/drools-purchase/input-schema.yaml` | Required integer input `amount` |
| `.codel/imports/drools-purchase/manifest.json` and its checksum | Host-generated file and tool identities and the read-only flag |

## Map DRL to Codel

The [input file](../../examples/plugins/drools/purchase.drl) declares a
`Purchase` with an integer amount and a string outcome. In this example
one fresh purchase enters each session. The two rules assign an outcome.

```drl
rule "Review large purchases"
when
    $p : Purchase( amount >= 100 )
then
    $p.setOutcome("REVIEW");
end

rule "Approve small purchases"
when
    $p : Purchase( amount < 100 )
then
    $p.setOutcome("APPROVE");
end
```

The [translator](../../examples/plugins/drools/drools.py) checks that the
two predicates use the same threshold and complementary operators. Exactly
one predicate is true for every valid amount. That makes it safe to use
the second outcome as the default in the generated pipeline.

```yaml
decision:
  - when: facts.amount >= 100
    results: {outcome: REVIEW}
  - default: true
    results: {outcome: APPROVE}
```

The demo changes the threshold in `candidate/registry.yaml` from 100 to 120.
The exporter rewrites the threshold in **both** original DRL guards. It
uses the matched operators to identify the rules even if their order changes.

| Amount | Original policy | After DRL export and re-import |
| ---: | --- | --- |
| 99 | `APPROVE` | `APPROVE` |
| 100 | `REVIEW` | `APPROVE` |
| 110 | `REVIEW` | `APPROVE` |
| 119 | `REVIEW` | `APPROVE` |
| 120 | `REVIEW` | `REVIEW` |
| 121 | `REVIEW` | `REVIEW` |

**Supported subset.** The example accepts only the illustrated UTF-8
`package demo` declaration, `Purchase` type and two named rules, in either
order. Both use `$p`, a nonnegative Java `int` threshold and a single
`setOutcome` call with `APPROVE`, `REVIEW` or `DECLINE`. Use inputs in the
Java `int` range when comparing results. Extra clauses, comments, rule
attributes, joins, updates and arbitrary Java code are outside the example.
The parser consumes the entire file and rejects unsupported syntax with
`E_DROOLS_UNSUPPORTED`. It never executes the source actions.

For a larger migration, use a parser for the required
[Drools rule language](https://docs.drools.org/latest/drools-docs/drools/language-reference/index.html).
Test against the original engine with matching inputs and session state.
Rule ordering, repeated activations and side effects need explicit semantics
before they can be converted.

## Export an edited policy

After running the demo, try **150** as a second threshold. Use a new
candidate and a new export directory. Keep the same CLI and plugin binaries
throughout the round trip. Keep `original/.codel/` unchanged because
the exporter needs the exact DRL snapshot and the host checks its manifest.

```sh
(
  set -eu
  cd drools-demo
  export CORINT_INSTALL_PREFIX="$PWD/deployment"
  mkdir candidate-150
  cp original/policies/drools-purchase/input-schema.yaml candidate-150/
  sed 's/facts[.]amount >= 100$/facts.amount >= 150/' original/policies/drools-purchase/registry.yaml > candidate-150/registry.yaml
  codel compile --offline --policy candidate-150
  codel plugin export --offline --instance local-review --source original --codel candidate-150 --out export-150
  codel plugin verify --offline --instance local-review --source original --package export-150
  cat export-150/changes.json
  cat export-150/native/purchase.drl
  codel plugin import --instance local-review --scope export-150/native/purchase.drl --out reimport-150
  diff -r candidate-150 reimport-150/policies/drools-purchase
  codel execute --offline --policy reimport-150/policies/drools-purchase --facts "$PWD/request-120.json"
)
```

The last command should return `APPROVE`. The DRL now contains
`Purchase( amount >= 150 )` and `Purchase( amount < 150 )`.

**Editable fields.** Change the threshold or either outcome in the generated
registry. Keep the integer within 0 through 2147483647 and use `APPROVE`,
`REVIEW` or `DECLINE`. Leave the file set, schema, operators, structure
and formatting intact. The example only accepts the generated YAML layout.

The plugin parses the snapshot and replaces only the matched literals, from
right to left, preserving rule names, order, whitespace and line endings.
It translates the result back to Codel and rejects the edit if it cannot
reproduce the candidate exactly. An unchanged export preserves the source
bytes and produces an empty change list.

`verify` checks that a second export from the frozen candidate is
reproducible. Re-importing and comparing the files checks the opposite
direction. For independent behavioral validation, run both DRL files in
Drools with one fresh `Purchase` per session and compare `outcome` against
Codel for the same amounts. The local script runs only Codel.

## Package a plugin

The demo source contains four pieces you can adapt.

| File | Responsibility |
| --- | --- |
| [plugin.json](../../examples/plugins/drools/plugin.json) | Names the host, executable, protocol and capabilities. |
| [template.yaml](../../examples/plugins/drools/template.yaml) | Supplies the initial instance configuration. Ship no credentials. |
| [drools.py](../../examples/plugins/drools/drools.py) | Implements the handshake and translates the source. |
| [scripts/plugin.py](../../examples/plugins/drools/scripts/plugin.py) | Builds the archive for the current platform. |

Keep the three names distinct. The registry uses the plugin ID
`drools-policy`. The instance `local-review` selects its configuration and
version. Protocol 1 identifies the converter as `drools` via
`protocol.adapter_id` and requires the executable name `codel-adapter-drools`.
Use lowercase letters, digits and single hyphens for identifiers.

The following commands reproduce the packaging and installation steps in
a second isolated directory. Run them in Bash with the CLI on your PATH.
A source workspace can run code on your machine. Use only trusted sources.

```sh
(
  set -eu
  work=$(mktemp -d)
  export CORINT_INSTALL_PREFIX="$work/deployment"
  codel plugin package --source examples/plugins/drools --output-dir "$work"
  archive="$work/drools.tar.gz"
  digest=$(python3 -c 'import hashlib,sys; print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$archive")
  codel plugin install "$archive" --archive-sha256 "$digest" --instance local-review
  codel plugin inspect --instance local-review
  codel plugin import --instance local-review --scope examples/plugins/drools/purchase.drl --out "$work/original"
  codel compile --offline --policy "$work/original/policies/drools-purchase"
  echo "$work"
)
```

For a local build you can compute the digest above. For a received archive,
obtain the expected SHA-256 independently from its publisher. Installation
runs the executable to check the handshake. This example embeds the local
Python interpreter path, which must have no spaces. For distribution, package
an executable compatible with the recipient's OS, CPU and installed runtime.

### Source and archive contracts

`codel plugin package --source DIR` runs `python3 -IB DIR/scripts/plugin.py
package` and forwards `--output-dir` as `--output`. The sample implements
only this command. A workspace with a compiler may also implement `build`
and `list` for the corresponding CLI source commands. The installer needs
only the resulting archive.

The Drools packager defaults to `examples/plugins/drools/dist/drools.tar.gz`.
It refuses to overwrite an existing archive. Use a fresh `--output-dir` for
each build. Optional filters are `--customer demo`, `--type policy-adapter`
and `--component codel-adapter-drools`. Python needs no compilation, so
`--no-build` also works. Use `--binary FILE` only with a trusted prebuilt
executable implementing this descriptor. `install --instance` pins its template
and executable to the packaged version.

The [installer](../../packages/codel-plugin-host/src/plugin/archive.rs)
reads a gzip-compressed tar with a single top-level directory. The example
creates this layout.

```text
drools/
├── bin/codel-adapter-drools
├── demo/policy/plugin.json
├── demo/policy/template.yaml
├── manifest.json
└── SHA256SUMS
```

The packager adds `version` and `platform` to the descriptor. The schema 2
manifest binds the customer, platform, components and SHA-256 of each payload
file. Its component paths are relative to the archive root. The descriptor's
template and asset paths are relative to its own directory. `SHA256SUMS`
also covers the manifest. Use regular files, one immutable version per build
and a new version number when any installed file changes.

## Protocol 1

The [wire types](../../packages/codel-adapter-contract/src/lib.rs) and
[host](../../packages/codel-plugin-host/src/lib.rs) define the exchange.
Protocol 1 runs one process per call in `oneshot` mode. Read one JSON object
per line from stdin and flush each reply on stdout. Keep every reply within
1 MiB including the newline. Send no log lines on stdout. The default
startup and request timeouts are 10 and 120 seconds.

First the host sends a handshake. The second line below is the plugin reply.

```jsonl
{"op":"describe","supported_protocols":[1]}
{"op":"describe","protocol":1,"adapter_id":"drools","adapter_version":"1.2.0","operations":["import","export"],"source_formats":["drools-drl/purchase-v1"]}
```

The version and identity must match the installed descriptor. Include
every declared operation and format. Exit successfully if stdin closes
after the handshake. Otherwise read one request and send one response.
The following paths are illustrative. Always use the paths in the request.
The host runs the instance in a private working directory with its execution
copy. For import and publish, resolve a staged `ca.pem` relative to the
directory containing `config_path`. A null optional CA filename skips staging.
The staged certificate content contributes to import identity. Prefer distinct
account paths per operation. If paths coincide, only the current operation's
declared environment variable is passed. A password reference must match it.

```jsonl
{"op":"import","protocol":1,"inputs":{"scope":"/work/scope"},"config_path":"/work/config.yaml","output":"/work/out"}
{"op":"import","protocol":1,"ok":true,"artifacts":{"policies":"policies.json"},"diagnostics":[]}
```

The scope file is plugin-specific. This example accepts DRL directly.
The host stages a copy, so infer its format from the contract rather than
a filename extension. The executable also runs from a temporary copy.
Use the supplied paths for data, and never depend on adjacent source files.

| Operation | Request inputs | Plugin responsibility |
| --- | --- | --- |
| `import` | `scope` or `selection` | Write a private translation and return the index name as `artifacts.policies`. |
| `export` | `source`, `codel` | Produce `native/` and `changes.json`. Return `native` and `changes` paths. Reject edits that cannot be represented faithfully. |
| `publish` | `package` | Check the destination and baseline, apply approved changes and return a receipt. Handle retries without applying the same change twice. |

### Import translation and repository validation

File imports receive `inputs.scope`. A plugin declaring
`capabilities.policy_selection: true` receives `inputs.selection` instead,
a path to JSON such as `{"all":false,"policies":["10","21"]}`.
All imports use the same private output contract. For example, Drools writes
`policies.json` containing `[{"id":"purchase","read_only":false}]` and
a directory named `purchase/` containing the following files.

| Translation file | Host destination |
| --- | --- |
| `resources.json` | Map of relative resource names to YAML strings. The SDK writes them under `policies/drools-purchase/`. Include `registry.yaml` and `input-schema.yaml`. |
| `snapshot/`, `source-map.json`, optional `review-report.json` | Preserved under `.codel/imports/drools-purchase/` with a sealed `baseline/` copy. |
| Optional `resources.yaml` and `cases.json` | `config/drools-purchase/resources.yaml` and `test/drools-purchase/cases.json` |

The host forms each set name from the protocol adapter ID and the source
ID joined by a hyphen. Use lowercase ASCII letters, digits, hyphens and
underscores, with at most 64 bytes in the combined name. Supply a unique
source ID per entry and exactly the requested IDs for a selection.
The [workspace writer](../../packages/codel-sdk-rust/src/policy_workspace.rs)
creates the three repository directories, rejects unexpected paths and
validates the result with `PolicyRepository::open` before atomic publication.
The private plugin output is discarded. A missing schema, malformed set or
legacy layout fails the whole import. Test the finished workspace with
`codel repo validate` and `codel repo list`.

### Offline export and verification

Only import and publish receive a temporary configuration. See
[instance credentials](../cli/plugins.md#instance-credentials) for account
selection. Write regular files under the output path. Codel owns
`manifest.json`, `manifest.sha256` and `codel-input/`. The CLI implements
`verify` by repeating export with frozen input, so keep exports deterministic.
Advertise only implemented operations. The example implements import and
export. Here is the exchange for an offline export.

```jsonl
{"op":"export","protocol":1,"inputs":{"source":"/work/source","codel":"/work/candidate"},"config_path":null,"output":"/work/out"}
{"op":"export","protocol":1,"ok":true,"artifacts":{"native":"native","changes":"changes.json"},"diagnostics":[]}
```

On failure echo the operation and protocol with a stable diagnostic.
Keep secrets and raw source data out of error messages.

```json
{"op":"import","protocol":1,"ok":false,"artifacts":{},"diagnostics":[{"code":"E_DROOLS_UNSUPPORTED","message":"Expected exactly one >= rule and one < rule."}]}
```

## Test the converter

```sh
python3 -m unittest discover -s examples/plugins/drools -v
```

The [tests](../../examples/plugins/drools/test_drools.py) cover identical
round trips, reversed rule order, line endings, outcome edits and unsupported
source or candidate changes. For plugins that also implement publication,
test stale-source conflicts, rollback and retries in a disposable destination.

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-23 | Specify packaging defaults, execution directories and certificate handling. |
| 2026-12-23 | Define the host-owned repository layout and translation contract for all imports. |
| 2026-12-23 | Add DRL export, deterministic verification, re-import and converter tests. |
| 2026-12-23 | Add the runnable Drools import example, packaging contract and protocol walkthrough. |
