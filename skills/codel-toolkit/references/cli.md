# Using the Codel CLI

## Verify the executable

Check project scripts and the executable in the environment that will run the check.
Confirm the tool's identity, language support, syntax and options from its
own documentation or help. An executable name or a successful help command
alone provides no policy validation evidence.

If the executable is unavailable or incompatible, identify the gap. For
policy checks, use a compatible [SDK](sdk.md) if present or perform the
available [source checks](policy-authoring.md#check-the-source). Mark the
remaining stages unverified. Never invent flags from operation names.

## Run from a Codel checkout

Use `cargo run --locked -p codel-cli -- compile --policy <policy-root>` with a
Registry and input schema. Use `--entry` and `--input` for nondefault paths.
Select a single directory containing the Registry with `--policy` or `-p`.
The current directory is the default. Relative `--facts` or `-f` paths resolve
inside the selected directory. Run `test` with separate request and expectation
files. Add `--resources FILE` to `compile` and `test` for in-memory checks from
`resources.yaml`. Public JSON snapshots from `catalog export` cannot be passed to
`--resources`. Playground replay packages supply their frozen contracts automatically.
Live `execute` and `explain` can use the operator's runtime home or explicit
`--resources FILE`. Only run trusted policies against authorized resources.
With `--offline` or `--fixture`, both commands read `--resources FILE` for
contract checks without opening providers. A replay uses only its recorded observations.

For an authorized live database check, use `codel catalog check --resources FILE`.
Add `--provider ID` to check just one SQL source. The full check requires
every SQL query provider to be configured. Report any unverified fields.
The command opens database connections and leaves the offline catalog unchanged.

## Format policy files

After generating or modifying policy files, run `codel fmt --policy "$POLICY_DIR"`
in write mode for each affected Registry. From a Codel checkout, use the
local implementation with the same arguments.

```sh
cargo run --locked -p codel-cli -- fmt --policy "$POLICY_DIR"
```

Use the same root, `--entry` and `--input` as compilation. The formatter
follows imports and includes the input schema. Leave `resources.yaml` alone
for policy edits. Use `step` and `route` for Pipeline declarations. Keep Table `rows` plural.
Formatting converts legacy `&&`, `||` and unary `!` in single-line guards to
`all`, `any` and `not` where it can preserve evaluation order.
For `prefer_double_quotes` or a YAML punctuation diagnostic, inspect the
reported line and column. Run `fmt` to quote recoverable one-line strings
across imports, then recompile. Keep comments separate from data.
Keep Model and Graph inputs with their Pipeline steps. In each Ruleset, `fmt` puts `mode` immediately after `name`,
or after `id` if the Ruleset has no name. Format `ruleset.rules` vertically with
one ID per line in evaluation order and no blank lines between IDs.
Preserve plural path lists under `import`.
For a declared array, `fmt` can rewrite literal membership in a one-line
condition to `facts.roles contains "admin"` or `facts.roles not contains "guest"`.
Review changed conditions and keep the input schema aligned with the policy.
Formatting requires no credentials or live connections. Check the exit status
and review the changed paths. Fix failures and rerun after the last edit.
If formatting remains blocked, identify the affected files and the cause.
Use `fmt --check` for read-only review or to verify the write.

## Choose the operation

Map them to commands actually supported by the detected release.

| Task | Inputs and checks |
|---|---|
| Validate source | Use the Registry language. Check isolated files with `codel validate --entry FILE` under the selected policy root. Check scalar decoding, header syntax, shape and diagnostics. |
| Resolve references | Use the Registry entry and explicit import root. Apply its `codel` value to all dependencies. Check reachable files, direct imports, duplicate IDs and cycles. Distinguish missing imports from unresolved targets using the operation and code. |
| Compile | Include the request schema and all reachable resources. Check expression types, optional reads and control flow. |
| Evaluate or test | Use sample facts, controlled providers and independent expected outcomes. Compare fields, reasons, intents and effects. |
| Explain or replay | Use the matching policy revision and trace or recorded observations. Keep replay free of live effects. |

A command can combine stages. Inspect what it actually checked. Keep
independent policy roots separate, even when their resources share names.
For a repository change, include every affected entry. For a fragment,
state which references or input types could not be checked.

## Diagnose results

- Prefer machine-readable diagnostics when supported. Check both process
  status and the reported result. A failure to load a file, malformed
  invocation or missing binary calls for a different fix from a policy error.
- Use stage, source path, field pointer and diagnostic code to locate the
  cause. Include line and column only when supplied. Resolve dependent
  errors after the originating failure. Omit sensitive provider values.
- Recheck the final files after editing. Earlier results cover the earlier
  inputs only. For CI, use the same root, entry set, tool version and schema
  as the local check. Preserve a failing exit status when formatting output.
- Report the command and scope, including skipped files, unchecked references,
  absent input contracts or untested execution. Passing static checks does
  not establish provider availability, data freshness or business behavior.

## Starting a new local policy

Use `codel init --policy <new-or-empty-directory>` to create a self-contained
example. For an existing policy keep the current root and edit in place. Run
`codel test --policy <directory>` against the updated request and expected files.

## Compare an edit

Read the optional `warnings` array on a successful `compile`. For
`prefer_all`, `prefer_any`, `prefer_not` or `double_negation`, find the condition using `source` and
`field`. Review any `suggestion` as a replacement for that whole condition.
Check remaining warnings manually after formatting. Recompile after
editing.

Run `lint` and `fmt --check` on the formatted policy with the intended root.
Use `test --coverage` with aligned request and expectation files. Inspect
missed branches and add cases for any changed decision path. Use
`diff --policy <before> --against <after> --facts requests.json` for local
policies with shared inputs. Review changes to set fields, actions and reasons
even for the same outcome. Check `codel diff --help` for sampling options.

For all per-request results use independent Record backtesting.
Run `codel backtest --policy <candidate> --baseline <baseline> --dataset <records.jsonl>
--output <new-directory> --progress jsonl`. Verify the completed manifest
and report exclusions, including ambiguous observations. For independent Events, use
`codel backtest --policy <candidate> --dataset <events.jsonl> --output <new-directory>`.
Records require `--baseline`. Events can run with or without a baseline.
Only independent mode is available. Check `codel backtest --help` for options.

For a sampled report use `codel diff --policy <baseline> --against <candidate>
--records <history> --report <new-file>`. Verify the baseline revision before
comparing. Report missing observations, errors and incomparable counts next
to the comparable denominator. Do not substitute live data for a missing
call or report a clean comparison based only on zero changed rows.
For a synthetic suite, `test` automatically checks `fixtures.json` beside
the selected Registry. Use `execute` or `explain` with `--fixture <path>`
and optionally `--fixture-case <name>` to run one case offline. Use
`--action-mode SIMULATE --resources FILE` to inspect delivery routes offline.
For recorded observations, pass the exact observation array and original
`--as-of`. Keep recordings private. Never dispatch from a fixture.
