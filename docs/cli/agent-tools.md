# Agent tools

Start with `codel capabilities` for the build, language manifest, enabled
runtime, Catalog format, commands and schemas. Use `codel spec rules R005`,
`codel spec feature` or `codel spec errors E_TYPE` for language details.
`codel schema NAME` prints a self-contained Draft 7 schema for
`expected`, `fixture`, `patch`, `verify`, `evidence` or `verification-report`. Semantic checks follow decoding.

## Offline workflow

Run these commands from a policy directory. Use `--resources FILE` to
read an approved `resources.yaml` directly. Adjust its path to your deployment. The host supplies expectations and
keeps them outside the candidate's write permissions.

```sh
codel lint --offline --strict --resources ../resources.yaml
codel test --offline --resources ../resources.yaml --fixture fixtures.json --evidence
codel execute --offline --resources ../resources.yaml --fixture fixtures.json --evidence
codel explain --offline --resources ../resources.yaml --fixture fixtures.json --record row.json
codel replay --offline --resources ../resources.yaml --record row.json
codel diff --offline --resources ../resources.yaml --against ../candidate --records row.json --check-effects
```

`--offline` bypasses the daemon and runtime home. It reads an explicit
`--resources FILE` for local contract checks and rejects live delivery.
Evaluation uses fixture evidence or runs without providers. Explicit report and record files can
still be written. Ordinary RETURN_ONLY execution can call providers and
commit State. Keep Records, source definitions, counterexample inputs and
diagnostic details within the authorized workspace.

`--evidence` wraps a cacheable command result with protocol, engine and
language versions, source revision, input schema digest, mode, offline
flag and Catalog revision. File digests cover the exact bytes read for
facts, expectations, fixtures and replay inputs when present. A null
Catalog revision leaves provider contracts unverified. Evaluations also report Unix seconds. Test suites report times
in case order. For a standalone Record created with `--resources`, keep the
corresponding configuration revision. Supply it for replay or comparison.
Playground packages automatically load their frozen public contracts. [Historical comparisons](backtesting.md#compare-historical-records-offline)
use one snapshot for both policies.

Raw JSON rejects duplicate keys recursively. Fixture `timestamps` must
agree with the Catalog and any timestamp in the reply, including
precomputed aggregates. Fixture `check_args` matches
every occurrence by default. Append `#2` to a call ID to check just the
second occurrence within each case. Both checks apply when present. A key
must be exercised somewhere in the suite. Object checks compare named
arguments, other values compare exactly. A nonempty `state_after` checks
the listed committed State values. Use `"state_after": {}` to require no
committed writes, or omit it to skip this check. Arrays of requests require
corresponding expected decisions.

Use `lint --strict` to fail on warnings. `diff --gate` checks comparability
and feedback regressions. `--check-effects` additionally rejects decision
changes, changed observations or declared destinations and compatibility
review flags. The report separates observed differences from static
requirements. Physical delivery remains unverified. Save the report with
`--report` before reviewing an intentional change.

## Query and preview

```sh
codel inspect
codel inspect feature.used_tokens --resources ../resources.yaml
codel graph
codel graph feature.used_tokens
codel references feature.used_tokens
codel impact feature.used_tokens
codel impact --against ../candidate
codel generate-cases --offline -f request.json --limit 12
codel counterexamples --offline -f request.json --against ../candidate
codel coverage --offline -f requests.json
codel catalog diff old.json new.json
codel catalog impact --before old.json --after new.json --gate
codel fmt --file registry.yaml --dry-run
codel patch --dry-run edits.json
codel verify-changes --against ../candidate --allow-file registry.yaml --allow-resource pipeline.review
codel migrate --dry-run --from-release v0.1.1 --to 0.1
```

Pipeline `step_scopes` list additional facts known before each step's
guard on every incoming path. Read required facts and globally available
resources from their declarations. References are direct uses. Impact
follows possible consumers transitively.
Catalog fields use `asset.SOURCE.fields.FIELD`. Field and timestamp changes
can require review even if both snapshots type-check. A static path does
not establish that a request traversed it.

For the starter policy, replace REVISION with the current compile revision.

```json
{"revision":"REVISION","edits":[{"file":"registry.yaml","before":"amount >= 100","after":"amount >= 101"}]}
```

Each edit matches once, in order, within resolved source or the input
schema. Optional `sha256` checks the original file bytes. Preview compiles
in memory. Repeat allow flags to limit paths and normalized resources.
The comparison checks resolved sources and protects the standard root
request, expected, fixture and resource files and legacy snapshots, plus `fixtures.json`
beside the Registry. Repeat `--protect-file PATH` for custom inputs relative
to both policy roots. Use `/` between path components.
A missing file on both sides, a symlink or a path
outside the root is rejected for these explicit inputs. The host must
also review the full repository diff and publish atomically.

Migration is diagnostic only. Supply the originating release when known.
A historical 0.1 label alone cannot identify its source dialect. Review
the first incompatible declaration and rerun after repair. Explicit
EXPRESSION selectors have a mechanical removal suggestion.

## Find integer boundary changes

In a fresh working directory, generate a baseline policy and copy it
to a candidate directory.

```sh
codel init --policy demo
cp -R demo candidate
```

In `candidate/registry.yaml`, change `>= 100` to `> 100`. Run the
comparison from the same working directory. The gate exits with a
nonzero status because the decision changes at 100.

```sh
codel verify-changes --policy demo --against candidate --offline \
  --probe-boundaries demo/request.json --probe-as-of 1740000000 --deny-counterexamples
```

Use a JSON object as the seed request. For each direct comparison between
a top-level integer input and an integer literal in either policy, the
command tries the threshold and its two neighbors within the supported
integer range. Each probe replaces one field. Both policies use the same
time, which defaults to Unix second zero. Policies requiring external resources need
a [backtest](backtesting.md) with frozen observations instead.

Inspect `boundary_probes` for changed outcomes, output field names, effects
and excluded cases. Reproduce a reported case by setting the named field
to its reported value in the seed. The command sorts and deduplicates
field and value pairs and runs at most 128 probes. With
`--deny-counterexamples`, any difference, evaluation error, empty sample
or truncation fails the check. A passing sample covers only the tested
values. Use a verification suite for combinations of fields.

## Bounded verification

`codel verify --suite suite.json --candidate ../candidate` runs the baseline
first, then up to 32 candidates. An optional `--fixture` supplies baseline
replies. Named cases, calls and expectations in that file belong to
`test`. Use the suite's assertions for this run.

```json
{
  "schema_version": 1,
  "as_of": 1740000000,
  "facts": {},
  "domains": {"amount": {"boundary": 100}},
  "assertions": [
    {"id":"review","when":"facts.amount >= 100","outcome":"REVIEW","allow_state_writes":false},
    {"id":"small","when":"facts.amount < 100","outcome":"APPROVE","calls":[]}
  ]
}
```

Omit unused assertion fields. Explicit `null` is invalid for these fields.
Business values such as `set.total` can still be null.
Use explicit arrays or integer boundaries (previous, exact and next).
Domains replace top-level facts. The Cartesian product is limited to
10,000 cases. Guards use Codel conditions over request facts. Inspect
per-assertion coverage, call counts, witness variations and failed requests.
Call and Action targets must exist in the baseline or a candidate. Use
`service.ID.OPERATION` for a Service, `lookup.ID` for a Lookup,
`feature.ID` for a window query and `commit` for a State commit.
Use `"calls":[]` to forbid all calls. Both `verify` and `test` compare
numeric `set` values by value, so `5` matches `5.0`.

With candidates, use `"unchanged":true` to protect decisions and effects,
including the order of State reads, external calls and commits. Use
`"no_new_calls":true` to cap each call ID at its baseline count per request.
Each pair uses the same fixture replies. A failed baseline blocks comparison
at that point. Independent assertions still run on successful candidates
and can return counterexamples. The overall check still fails. A pass
applies only to the declared domain. A violation or insufficient evidence
returns a nonzero exit with a JSON report on stderr. For ordered events and
State see [backtesting](backtesting.md).

## Local protocols

Launch `codel mcp -p DIR` or `codel lsp -p DIR` with an optional
`--resources FILE`. Both use stdio and a fixed policy root.
The host loads contracts at startup. Neither tool opens providers,
dispatches Actions or writes policy files.

[MCP stdio](https://modelcontextprotocol.io/specification/2025-06-18/basic/transports)
uses newline-delimited JSON-RPC. Initialize and list tools. The available
tools are `codel_capabilities`, `codel_lint`, `codel_inspect` and
`codel_catalog`. Inspection omits the full definition. Grant access only
to trusted policy authors. [LSP](https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/)
uses Content-Length framing, full-document changes and UTF-16 positions.
Open the policy entry or its dependencies. While an expression is incomplete,
completion can use input fields and the last successfully compiled symbols.
Navigation requires a compiled policy and an unambiguous identifier.

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-31 | List `graph`, `impact --against`, `generate-cases`, `counterexamples`, and `coverage` commands. |
| 2026-12-22 | Generate both policy directories for the boundary example. |
| 2026-12-22 | Describe integer threshold probes and the counterexample gate. |
