# Release Codel

## Scenario

Publish the stable Standard and Full CLI archives on GitHub. The default
release also publishes packages to crates.io, PyPI and npm. Branch pushes
and pull requests run CI. Publication requires a manual dispatch of
[Codel Release](../../.github/workflows/release.yml) after the tag is pushed.

## GitHub-only CLI release

Use `./scripts/release.sh --cli-only` for a CLI release without registry
uploads. Use `--dry-run --cli-only` to review the plan. For a version
already prepared on green main, use `--preflight --cli-only` and then
`--tag-prepared --cli-only`. These modes check GitHub for conflicts and
skip registry queries.

For an approved tag that has not been published, use `./scripts/release.sh --resume --cli-only`
or dispatch the tagged workflow directly with its version, build and commit.

```sh
gh workflow run release.yml --ref "v$version" -f github_only=true \
  -f version="$version" -f build="$build" -f commit="$sha"
```

Both release modes verify eight CLI archives, release notes, version,
manifest and SHA256SUMS. Each runner checks the README, offline spec,
toolkit, schemas, version, connectors, Playground and example policies in
both archives. After the `release` environment checks pass, the workflow
publishes the verified draft and marks it Latest. It checks
`gh api repos/corintai/Codel/releases/latest --jq .tag_name` up to five
times to allow for delayed updates or transient errors.
The default installer and Homebrew tap follow this CLI release even when
registry versions lag. Drafts and prereleases cannot become Latest.

A CLI-only release finishes here. Its frozen assets contain no registry
packages. Use a new version and build for a later combined release.

## Prerequisites

- Use a clean `main` checkout of `corintai/Codel`, Git, stable Rust, Python
  3.11+, GitHub CLI with permission to push to main and run Actions, and
  a signed-in Codex CLI. Set `VISUAL` or `EDITOR` to an editor that waits
  for you to finish, such as `code --wait`.
- Merge both workflows into the default branch. Configure the GitHub
  environment `release` for release tags, and restrict who can create
  or change `v*` tags. The workflow needs permission to write releases.
  Check the environment's deployment rules before dispatch. Without required
  reviewers, publication can proceed immediately. With required reviewers,
  expect separate approval requests for the CLI and registry jobs during a
  combined release. Allow `main` in the environment for tooling recovery.
- Configure trusted publishing for `corintai/Codel`, workflow `release.yml`
  and environment `release` on [PyPI](https://docs.pypi.org/trusted-publishers/),
  [npm](https://docs.npmjs.com/trusted-publishers/) and
  [crates.io](https://crates.io/docs/trusted-publishing). For a new PyPI
  project, configure a pending publisher for `corint-codel`.
- Confirm ownership of the npm scope `@corint` and availability of the
  seven crate names. When an initial upload requires credentials, configure
  GitHub environment secrets `CARGO_REGISTRY_TOKEN` and/or `NPM_TOKEN`
  with publish access. Remove them once trusted publishing is configured
  for every package, including the SDK and CLI platform packages. Keep
  credentials out of the checkout and release notes.

## Recover a prepared version with no tag

If main already contains a newer version and build than the latest stable
release, run `./scripts/release.sh --preflight` from a clean checkout with
the previous stable tag available. It prints the commit, version and build
on `origin/main` without fetching into the checkout. If HEAD differs, the
check still examines the local candidate. Repeat it on synchronized main
before tagging.

Authenticate `gh` with repository write access so GitHub includes draft
releases. Before each scan, the script checks that GitHub reports
`permissions.push` as true for the identity used by `gh`. Missing or
insufficient permissions stop the scan even if Git can push.
The check stops on a matching release tag, including a draft or
prerelease. Combined releases also check for existing registry packages. Inspect the
existing artifacts and recover the original release before proceeding.
GitHub and registry query failures stop the check. Preflight publishes
nothing.

After verifying the committed notes and source, use
`./scripts/release.sh --tag-prepared` to repeat the checks on green main
and confirm the exact tag. This reuses the existing version and build.
After confirmation the script repeats the release scan, then checks
local and remote main against the approved commit before tagging.
If remote main changes during the push, the tag stays on origin and
the script stops before triggering the workflow. Inspect both commits
and the tag before deciding whether to resume.

If the tag push was interrupted, run `--preflight` again. A local-only
annotated tag pointing at the prepared commit can be reused by
`--tag-prepared` after the usual checks and confirmation. The script pushes
the same tag object without forcing an update. If origin already has the
matching tag, use `--resume`. A fresh checkout can fetch it during sync.
Conflicting tag objects, including different annotations for the same
commit, require manual inspection. Never dispatch from a local-only tag.

## Steps

1. Merge the feature PRs and wait for main CI. Run `git switch main`.
2. Optionally run `./scripts/release.sh --preview` for notes and a version
   suggestion, or `./scripts/release.sh --dry-run` to edit the notes and
   inspect the full plan. Both fetch tags and fast-forward the checkout.
   Neither commits, tags, pushes nor dispatches.
3. Run `./scripts/release.sh`. Compare CLI changes with the last stable tag.
   Combined releases also cover SDK changes since the last stable tag with
   registry artifacts, including intervening CLI-only releases. Check actual
   registry availability if a previous upload failed. Without a baseline,
   use the full history. Codex uses commits, merged PRs and local Git changes.
   The script saves notes in `dist/release/<commit>/<mode>/RELEASE_NOTES.md`,
   where the mode is `cli` or `combined`. Review the English Markdown,
   including any breaking changes. Save and close the editor, then accept,
   edit, regenerate or save and exit. Use `--notes-file path/to/notes.md`
   to supply a draft. Manual editing also works when Codex is unavailable.
4. Review the recommendation based on the edited notes and code. Accept
   it or enter a stable `X.Y.Z`. The initial default is 0.1.0. Before 1.0
   breaking changes increment the minor version. Enter 1.0.0 explicitly
   when ready. Empty input with no recommendation cancels publication.
5. Review the SHA, changed files, notes, date and integer Shanghai build ID
   (`yyyyMMddHHmm`). Type the exact tag, for example `v0.1.0`, to authorize
   the version commit, atomic push to main with its tag and publication.
   The script checks the workspace, waits for CI on the version commit,
   then dispatches the tagged workflow. Monitor it in GitHub Actions.

The [product metadata](../../version.json) keeps the changelog as an array
of Markdown lines, including empty lines. Build zero is reserved for the
initial checkout. Each new release uses a later minute. Language versions
remain in [spec/versions.json](../../spec/versions.json).

### Changing a language version's status

A product release leaves the language version unchanged unless you also
change the [language manifest](../../spec/versions.json). See the
[version fields](../../spec/README.md) for their meanings.

- Find proposed versions by filtering for `status: "draft"`.
- To release a draft, set its status to `released` and update `latest_supported`.
- To retire a version, remove its entry. If it was the latest supported
  version, select another released entry or set `latest_supported` to `null`.

Keep the existing policy files and version directory names. Check that the
manifest still identifies the intended supported versions.

## Verification

The workflow tests the unpacked CLI, Python wheels and npm packages on
Linux x64 and ARM64 (glibc), and macOS Intel and Apple Silicon. Python
and Node use bundled libraries. Rust packages are tested with a standalone
consumer. Java and Go stay in source contract tests. The Java Maven project version is local to those tests and is outside the published package version checks.

### Package READMEs

Edit release descriptions in `docs/packages/`. Use absolute URLs to guides
and fragment links for headings on the same page. The standalone CLI
README can also link to files bundled with the executable.

| Distribution | Source for the packaged `README.md` |
|---|---|
| All seven published Rust crates | [Rust package overview](../packages/README.md) |
| Standalone CLI archive | [CLI archive](../packages/cli/README.md) |
| `@corint/codel-cli` | [npm CLI](../packages/cli-npm/README.md) |
| Older npm CLI archives without the complete offline bundle | [Legacy CLI template](../packages/cli-npm/legacy.md) |
| `@corint/codel` | [TypeScript SDK](../packages/typescript/README.md) |
| PyPI `corint-codel` | [Python project description](../packages/python/README.md) |

Run `./scripts/release/check-local.sh --cli-only` to rehearse both CLI
editions and their upgrade checks in a temporary directory. Run
`./scripts/test.sh release` for the combined packaging checks.
The registry checks also compare the installed npm READMEs and Python
project description with the release checkout.

For a source-only TypeScript tarball, run `npm pack` in
`packages/codel-sdk-typescript` with lifecycle scripts enabled. The hooks
temporarily link the central README. Use `scripts/package-bindings.sh`
for the release tarballs with the native library and offline spec.

Keep integration instructions in the [SDK guides](../sdk/README.md)
and the [CLI reference](../cli/README.md).

### Offline specification and toolkit

Build all artifacts from the same checkout. Compare the full
[specification](../../spec/README.md) with each package, including
`versions.json`, every language version and its nested schemas. The CLI
also ships [Codel Toolkit](../../skills/codel-toolkit/SKILL.md). The
installation checks compare the files with the checkout byte for byte.

| Distribution | How to locate the bundled files |
|---|---|
| CLI archive and main npm CLI package | `spec/` and `skills/codel-toolkit/` at the package root |
| Standalone executable | [`codel spec --path` and `codel skill --path`](../cli/README.md#offline-specification-and-agent-skill) |
| Rust crate | `spec/` at the crate root and `codel::spec::FILES` in the library |
| Python wheel | `importlib.resources.files("corint_codel").joinpath("spec")` |
| TypeScript npm package | `require.resolve("@corint/codel/spec/versions.json")` |
| Java source build | `/spec/versions.json` and sibling documents on the JAR classpath |
| Go source build | `codel.Spec()` returns files from the linked native library keyed by relative path |

The CLI installer never links skills into an agent directory. Test
`codel skill --link DIR` only with a disposable skills directory. A
backfill takes offline files only from the original CLI archive. If the
spec index, version manifest or toolkit entry is missing, the npm package
uses the legacy description with the requested version substituted for
`VERSION`.

### Release artifacts

Build Full first. The Standard executable embeds the digest of its matching
Full archive for same-version upgrades. Keep both files from the same build.
Only GitHub Releases carries the prebuilt Full CLI. The Homebrew formula
selects the four archives without a `-full` suffix. npm CLI packages,
npm runtime packages and PyPI wheels carry Standard. Rust crates publish
source with optional connector features. The upgrade test runs
against both local archives in an isolated prefix and checks rollback,
a damaged download and recovery of Playground history.

A combined release draft contains eight CLI archives (Standard and Full on four platforms), seven crates, four wheels, ten npm
archives, the notes, version, manifest and SHA256SUMS. Rust publishes
`codel-lang`, `codel-compiler`, `codel-engine`, `codel-connectors`,
`codel-inference`, `codel-runtime` and `codel` in that order.
npm publishes `@corint/codel-linux-x64`, `@corint/codel-linux-arm64`,
`@corint/codel-darwin-x64` and `@corint/codel-darwin-arm64` before the
main SDK `@corint/codel`. The CLI uses the same four suffixes under
`@corint/codel-cli-*` and publishes `@corint/codel-cli` last. Use
`corintai/Codel` as the GitHub source for all ten npm trusted publishers.
PyPI receives the platform wheels. Registry uploads start after GitHub
Latest has been verified. After the Rust packages are verified, PyPI and npm
uploads can succeed independently. Both must pass the registry installation
tests. A registry failure leaves the verified CLI available on GitHub.

For a local packaging rehearsal use a fresh output directory. On Linux
install `auditwheel` and `patchelf` in the build environment. Use Node 24
and Python with pip and venv.

```sh
export CODEL_DIST="$(mktemp -d)"
./scripts/release/package-cli.sh
./scripts/release/check-archives.sh
python3 -B scripts/release/check_upgrade.py
./scripts/package-bindings.sh
./scripts/release/check-install.sh
./scripts/release/check-cli.sh
cargo package --locked -p codel-lang -p codel-compiler -p codel-engine \
  -p codel-connectors -p codel-inference -p codel-runtime -p codel
cp target/package/*.crate "$CODEL_DIST/"
./scripts/release/check-rust.sh
```

Check the final assets with `shasum -a 256 -c SHA256SUMS` in the download
directory. Update clients should compare the integer build from
[latest published metadata](https://github.com/corintai/Codel/releases/latest/download/version.json)
with `codel version --json`. Main may contain a pending release.

### CLI distribution

- The [Bash installer](../../scripts/install.sh) reads the latest public
  `SHA256SUMS` and downloads the matching versioned archive. It is available
  from GitHub Raw after the script reaches `main`. Check the [default and custom installation paths](../cli/README.md#installation) when changing the installer.
- The [Homebrew tap](https://github.com/corintai/homebrew-tap) tracks
  the latest public release every six hours. Run **Update Codel** in the tap
  to sync immediately. It verifies the four Standard archives and needs write access
  only to its own repository.
- The release workflow installs the packed CLI locally on each runner and
  checks the public npm command after the registry uploads.
  Keep `NPM_TOKEN` authorized for the five new CLI packages until trusted
  publishing is set up for them.

### Existing releases without npm CLI packages

Use current release tools on `main`. Pass the archived version explicitly
to both packaging and verification. Leave `version.json` and the release
tag unchanged. These commands only download, package and test.

```sh
assets=$(mktemp -d)
export CODEL_DIST="$(mktemp -d)"
gh release download v0.1.0 -R corintai/Codel -p 'codel-cli-*.tar.gz' -p SHA256SUMS -D "$assets"
python3 scripts/release/cli_npm.py --version 0.1.0 --release-dir "$assets"
./scripts/release/check-cli.sh --version 0.1.0
```

After approval, repeat the packaging command with `--publish` on an
npm-authenticated machine. Verify with
`./scripts/release/check-cli.sh --version 0.1.0 --registry`.
Legacy checks validate the versioned description, launcher and demo.
Current releases must also pass offline spec and toolkit checks.

## FAQ

**What if main changes during review?** Start again from the new green
commit. A non-fast-forward push fails without replacing remote history.

**What if a job fails after the push?** Inspect the failed step, correct
any external configuration, then run `./scripts/release.sh --resume`.
Keep `--cli-only` for an unfinished CLI-only draft. The workflow checks
the tag, version, build, release mode and checksums before reusing files.
Duplicate drafts, changed checksums and superseded versions stop the run.

**What if the CLI is already public?** A CLI-only release has no remaining
uploads. A combined release can resume registry publication when its CLI
is still Latest. Matching package files are skipped. A retry never moves
Latest for a public release. If the marker differs, inspect it separately
before continuing. Never replace an uploaded version or move a published tag.

**What if publication tooling needs a fix after an upload?** Keep the tag
and packages intact. Merge only the release scripts, workflow and runbook
fixes into `main`. After CI passes, run
`./scripts/release.sh --resume --use-main-workflow`. This requires a frozen
draft or published release with `SHA256SUMS` and a release environment that permits `main`.
The workflow rechecks both commits and the assets, skips rebuilding and
runs the corrected draft verification, upload and registry checks from the
workflow commit against the original tagged product source.

**What if npm is still processing a package?** The workflow waits up to
20 minutes for the runtime packages to appear and checks their integrity
before submitting the SDK. If it times out, confirm that the accepted
versions are visible on npm before resuming to avoid a duplicate upload.

**What if upload stopped before SHA256SUMS?** The workflow checks partial
draft assets against the rebuild before adding missing files. Investigate
any differences before retrying. Registry uploads only begin after the
checksum file, all release assets and GitHub Latest are verified.

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-22 | Link to the shared installation prefix and overrides. |
| 2026-12-22 | Verify draft visibility and recheck main around prepared tag pushes. |
| 2026-12-22 | Check for GitHub drafts and display the remote main version during preflight. |
| 2026-12-22 | Explain how to retry an interrupted prepared tag push. |
| 2026-12-22 | Check for existing packages before tagging an already prepared version. |
| 2026-12-21 | Map package descriptions and verify installed README content. |
| 2026-12-16 | Verify the offline language specification and opt-in CLI toolkit in release packages. |
| 2026-12-16 | Separate language version status changes from product releases. |
| 2026-12-15 | Include the runtime, connectors and inference crates in packaging and consumer checks. |
| 2026-12-15 | Document CLI installation, npm packaging and Homebrew updates. |
| 2026-12-15 | Account for delayed npm processing. |
| 2026-12-15 | Clarify independent PyPI and npm uploads. |
| 2026-12-15 | Document how to resume a verified draft after a publishing fix. |
| 2026-12-15 | Set the initial product version to 0.1.0 for Codel language 0.2. |
| 2026-12-15 | Use the `@corint` npm scope for the SDK and its runtime packages. |
| 2026-12-15 | Document the post-merge release workflow, installation tests and recovery. |
