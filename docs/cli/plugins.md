# Using policy plugins

Use a trusted plugin to import a policy, edit a copy and produce a native change
package. The CLI runs each plugin locally, without the daemon. A plugin runs
with the invoking user's permissions. Only install binaries you trust.

[Install](#installation) · [Configure credentials](#instance-credentials) · [Import and review](#workflow) · [Develop a plugin](../guides/plugin-development.md)

## Try the Drools example

From the Codel repository root, start with a new directory called
`drools-demo/`. The script creates this directory for you. It needs Bash,
Python 3.9+ and the CLI built from this checkout.

```sh
cargo build --locked -p codel-cli
export PATH="$PWD/target/debug:$PATH"
bash examples/plugins/drools/demo.sh
```

The demo edits a copy of the Codel policy, changing the review threshold
from 100 to 120. The plugin writes both DRL rules to a new file, verifies
the export and imports it again. The script checks that the re-imported
policy matches the edited copy. All decisions in the demo run in Codel.

| Under `drools-demo/` | Contents |
| --- | --- |
| `original/.codel/imports/drools-purchase/snapshot/purchase.drl` | Unmodified [input](../../examples/plugins/drools/purchase.drl) |
| `original/policies/drools-purchase/registry.yaml` | Original Codel policy |
| `candidate/registry.yaml` | Edited Codel policy |
| `exported/native/purchase.drl` | New Drools file for review |
| `exported/changes.json` | Old and new values by rule |
| `reimported/policies/drools-purchase/` | Codel policy translated from the new DRL |

Compare the two decisions at 100. The original sends this purchase to
review and the new policy approves it.

```sh
codel plugin instances --prefix "$PWD/drools-demo/deployment"
codel plugin inspect --instance local-review --prefix "$PWD/drools-demo/deployment"
codel explain --offline --policy drools-demo/original/policies/drools-purchase --facts "$PWD/drools-demo/request-100.json"
codel explain --offline --policy drools-demo/reimported/policies/drools-purchase --facts "$PWD/drools-demo/request-100.json"
```

[Try a different threshold](../guides/plugin-development.md#export-an-edited-policy)
using a fresh output directory. The example supports import and export only.
No changes are published to a running Drools system. Later sections use
a separate example instance, `demo-prod`, for publication.

## Installation

Use `codel plugin` directly. Codel needs no platform login or daemon.
Install the runtime required by the plugin, if any. Set `archive` to the
package path and `trusted_digest` to its SHA-256 verified independently with
the publisher. Installation executes the plugin handshake.

```sh
export CORINT_INSTALL_PREFIX="$HOME/.corint"
codel plugin install "$archive" --archive-sha256 "$trusted_digest" --instance demo-prod
codel plugin list
codel plugin inspect demo-policy
codel plugin instances
codel plugin inspect --instance demo-prod
```

Codel uses the first available prefix in this order, an absolute `--prefix`,
`CORINT_INSTALL_PREFIX`, then `~/.corint`. Every plugin command uses just
`<prefix>/plugins`. The registry's `plugins` list records all releases for
that root. No parent or alternative directory is searched.

```text
plugins/
├── registry.yaml
├── installs/demo-policy-1.0.0/
│   ├── plugin.json
│   ├── codel-adapter-demo
│   └── template.yaml
└── instances/demo-prod/config.yaml
```

Use `codel plugin` for both registry management and policy operations.

| Command | Result |
| --- | --- |
| `codel plugin list` | Registered plugins and versions in the selected scope |
| `codel plugin instances` | Instance bindings and their status without executing a plugin or exposing credentials |
| `codel plugin inspect ID [--version VERSION]` | Registration and verified descriptor without starting the executable |
| `codel plugin inspect --instance NAME` | Live protocol handshake with the release selected by the instance, without database credentials |

For enabled policy instances, filter the `instances` result by `enabled` and
`type == "policy-adapter"`. An instance selects its pinned version or the
registered default. The CLI rejects combining `--instance` with an ID or
`--version` during inspection.

Every policy operation verifies the registry hashes of
the binary, descriptor, template and assets before running a pinned copy.
Unknown, disabled or modified releases fail closed. No directory scan can
activate an unregistered executable.

`install --instance NAME` creates a new instance from the **installed release's
template** and pins it to that release, even if a different default version is
disabled. An existing instance is never overwritten. Omit `--instance` to
register a release only. The first release becomes the default.

`init` without `--version` follows the default. `init --version` pins a release.
`use` changes the default for unpinned instances only. To move a pinned
instance, review its configuration against the new template and update
`plugin.version` explicitly. Recheck it with `inspect --instance NAME`.

```sh
codel plugin init demo-policy --instance demo-test --version 1.0.0
codel plugin use demo-policy 1.0.0
codel plugin disable demo-policy --version 1.0.0
codel plugin enable demo-policy --version 1.0.0
```

`plugin uninstall ID VERSION` removes an unbound release. Switch defaults
before deleting a default version if others remain. Source operations
(`list --source DIR`, `build --source DIR`, `package --source DIR`) run
the explicitly named trusted workspace's Python build tools.

### Automation

Use `--format json` for plugin commands in scripts. Registry reads keep their
array or object shape. Registry writes return `ok`, `operation` and `registry`.
Source commands return `ok`, `operation` and the build tool's stdout as `output`.
A management failure returns JSON on stderr with `code: E_PLUGIN` and exit
status 1. Policy operations report diagnostics on stdout and exit 1 on failure.

`--offline` allows local registry reads, inspection, export and verification.
Source commands, registry changes, import and publish return `E_USAGE` on
stderr with exit status 2 before dispatch. Offline mode provides no sandbox.

Applications hosting several deployments authenticate and authorize each
request before choosing its prefix, credentials and process sandbox.
Treat the prefix as a trusted deployment setting. Do not accept it from a
policy, instance or end user. A separate directory alone cannot sandbox code.
Instances in different roots may have identical names. Each uses the release
and credentials of its own root. The root is included in the request digest
to prevent accidental reuse of outputs across deployments.

## Instance credentials

Edit the generated instance's `config.yaml` (mode `0600`). Keep credentials
out of the source template and version control. Each account accepts a quoted
password or the exact variable reference declared by the installed plugin.
A literal password is stored in plaintext on disk. Protect the instance and
its backups. Only trusted operators should be able to change connection targets.

For example, this fragment shows the accounts in an Xiatiao 0.5.1 instance.
Keep the rest of the generated instance settings. Replace
the example password locally. Omit the publisher entirely for an import-only
instance.

```yaml
config:
  mysql:
    url: "mysql://mysql.example.invalid:3306/daily_reporting?ssl-mode=VERIFY_IDENTITY"
    reader:
      username: policy_reader
      password: 'replace-with-your-read-password'
    publisher:
      username: policy_publisher
      password: '${XIATIAO_MYSQL_PUBLISH_PASSWORD}'
```

For an environment-based reader password, use `${XIATIAO_MYSQL_READ_PASSWORD}`.
Values starting with `${` are reserved for exact references. Blank passwords,
undeclared variables and missing references fail before the plugin runs.
Xiatiao 0.5.1 requires `mysql.url`. Remove the separate host, port, database
and TLS fields. Keep credentials out of the URL and preserve the original
verification settings. With a private CA, append `&ssl-ca=mysql-ca.pem` and
place the certificate beside the instance configuration as a regular file
without links. The driver may use plaintext if you omit `ssl-mode`.

The trusted plugin descriptor declares `configuration.accounts` keyed by
operation. Each entry supplies a JSON Pointer `path` under `config` and a
permitted `env` variable ending in `_PASSWORD`. The optional
`configuration.ca_file` selects a filename directly or identifies a URL
query parameter with `{"path":"/mysql/url","query":"ssl-ca"}`. Codel copies
the file into the private working directory as `ca.pem`. The staged
certificate bytes contribute to the import request digest. Use a new output
directory after rotating the certificate. Codel removes
inactive accounts and passes only the selected password in the child's
cleared environment. The temporary configuration and request digest use a
variable reference in place of the password. Hosts running multiple
deployments must isolate their launch environments. Choosing a prefix
alone does not change the calling process's environment variables.

Inspect, export and verify receive no connection configuration or
credentials. Protocol 1 only supports `oneshot`. A configured persistent
mode is rejected.

For import, export, verify and publish, the host runs a pinned copy of the
executable. If the system temporary directory is mounted with `noexec`, set
`CODEL_PLUGIN_TMPDIR` to an existing, private, writable absolute directory
on a filesystem that permits execution. The host creates and cleans up a
separate workspace for each command.

## Workflow

### Select independent policies

For a plugin declaring `capabilities.policy_selection`, choose all policies or
one or more IDs. Xiatiao 0.2.0 uses root rule IDs. Substitute actual IDs below.

```sh
codel plugin import --instance policy-prod --all --out imported
codel plugin import --instance policy-prod --policy 10 --out selected
codel plugin import --instance policy-prod --policy 10,21 --out batch
```

Repeating `--policy` also works. Both forms write a complete
[policy repository](../examples.md#domain-policies). Use a fresh output
directory to fetch another snapshot. A repeat with the same inputs checks
the existing repository and returns the original receipt, preserving edits.

```sh
codel repo validate imported
codel repo list imported
codel compile --offline --policy imported/policies/xiatiao-10
```

Codel creates `policies/<adapter>-<id>/`, `config/` and `test/`. Resources
and test cases use the same set ID when supplied. The index
`.codel/imports/policies.json` maps source IDs to `policy_set` names and
lists each entry's `read_only` flag. Preserve the entire hidden directory,
including the original policy, snapshot, source map and manifests.
Older import layouts are rejected. Re-import into a new directory.

For an editable entry, edit the files in `policies/xiatiao-10/`.
Use `.codel/imports/xiatiao-10/baseline/` as the backtest baseline.
Pass the workspace root as `--source` and the original ID as `--policy`.
The ID can be omitted for a single set. Use `--codel DIR` to export a
separate candidate. Verification always uses the frozen export input.

```sh
codel plugin export --offline --instance policy-prod --source imported --policy 10 --out proposed
codel plugin verify --offline --instance policy-prod --source imported --policy 10 --package proposed
```

### Import from a file

With the demo deployment from [the Drools example](#try-the-drools-example),
use the DRL as the scope file. Run from the checkout root with fresh output
directories. The example produces one set named `drools-purchase`.

```sh
(
  export CORINT_INSTALL_PREFIX="$PWD/drools-demo/deployment"
  codel plugin import --instance local-review --scope examples/plugins/drools/purchase.drl --out original
  cp -R original/policies/drools-purchase candidate
  # Edit candidate, then check its behavior with tests or a backtest.
  codel plugin export --instance local-review --source original --codel candidate --out proposed --offline
  codel plugin verify --instance local-review --source original --package proposed --offline
)
```

Xiatiao 0.5.1 defaults to executable, read-only review policies. The first
failed check yields `DECLINE`, all executed checks passing yields `APPROVE`,
and no executed checks yields `REVIEW`. Validate these assumptions against
the source system before configuring editable decision semantics. Shared
leaves stay read-only even within editable policies.

A read-only import cannot be exported. Export checks the candidate and stores `native/`,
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
codel plugin publish --instance demo-prod --package proposed --expected-sha256 "$APPROVED_SHA256"
```

Import and publish reject `--offline`. Offline mode does not sandbox a plugin.
Instance handshakes and policy operations print JSON with `operation`, `protocol`, `ok` and `diagnostics`.
On success, `artifacts` contains the result. Check the exit status before use.

## Troubleshooting

| Symptom | Check |
| --- | --- |
| The CLI has no `plugin` command | Run `command -v codel` and `codel --help`. Use the [current source build](README.md#build-from-source) if your installed version predates the command. |
| No instances are listed | Use the installation prefix, not its `plugins/` subdirectory. If only the version was installed, create an instance with `codel plugin init`. |
| An instance is disabled | Check the reason in `codel plugin instances`. Check the plugin, its selected version and the instance's own `enabled` field. |
| An import cannot be exported | Check `artifacts.read_only` and the operations reported by `inspect --instance`. Keep the source package intact. |
| Output conflicts with an earlier run | Choose a new output directory for the changed input or tool version. |

## Implementing a plugin

Follow the [Drools walkthrough and protocol reference](../guides/plugin-development.md)
to build an executable, declare its capabilities and test a local installation.

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-23 | Document URL-based connections and CA files in query parameters. |
| 2026-12-23 | Use standard repositories and sealed per-policy import baselines. |
| 2026-12-23 | Document policy selection and per-policy import packages. |
| 2026-12-23 | Demonstrate editing Codel, exporting DRL and comparing the re-imported decisions. |
| 2026-12-23 | Add the isolated Drools example, troubleshooting and a dedicated development guide. |
| 2026-12-23 | Specify inline and environment passwords, operation-specific accounts and private CA handling. |
| 2026-12-23 | Use one deployment root for registration, instances, credential grants and output identity. |
| 2026-12-23 | Document release pinning, JSON output, offline errors, CA rotation and Xiatiao 0.5.1. |
| 2026-12-23 | Unify plugin management and policy execution under `codel plugin`. Document both inspect targets and the temporary directory override. |
| 2026-12-23 | Manage local releases with the file registry and select policy instances explicitly. |
| 2026-12-22 | Cover executable discovery and temporary directory restrictions. |
| 2026-12-22 | Describe default and custom plugin installation locations. |
| 2026-12-22 | Document CLI installation, protocol 1 and offline package verification. |
