# Release Codel

## Scenario

Publish a stable CLI and Rust, Python and TypeScript SDKs from a green
`main` commit. Branch pushes and pull requests run CI. Only a manual
dispatch of [Codel Release](../../.github/workflows/release.yml) can
publish. A tag push alone does not start it.

## Prerequisites

- Use a clean `main` checkout of `corintai/Codel`, Git, stable Rust, Python
  3.11+, GitHub CLI with permission to push to main and run Actions, and
  a signed-in Codex CLI. Set `VISUAL` or `EDITOR` to an editor that waits
  for you to finish, such as `code --wait`.
- Merge both workflows into the default branch. Configure the GitHub
  environment `release` for release tags, and restrict who can create
  or change `v*` tags. The workflow needs permission to write releases.
- Configure trusted publishing for `corintai/Codel`, workflow `release.yml`
  and environment `release` on [PyPI](https://docs.pypi.org/trusted-publishers/),
  [npm](https://docs.npmjs.com/trusted-publishers/) and
  [crates.io](https://crates.io/docs/trusted-publishing). For a new PyPI
  project, configure a pending publisher for `corint-codel`.
- Confirm ownership of the npm scope `@corint` and availability of the
  four crate names. When an initial upload requires credentials, configure
  GitHub environment secrets `CARGO_REGISTRY_TOKEN` and/or `NPM_TOKEN`
  with publish access. Remove them once trusted publishing is configured
  for every package, including the four npm platform packages. Keep
  credentials out of the checkout and release notes.

## Steps

1. Merge the feature PRs and wait for main CI. Run `git switch main`.
2. Optionally run `./scripts/release.sh --preview` for notes and a version
   suggestion, or `./scripts/release.sh --dry-run` to edit the notes and
   inspect the full plan. Both fetch tags and fast-forward the checkout.
   Neither commits, tags, pushes nor dispatches.
3. Run `./scripts/release.sh`. The comparison starts at the last published
   stable tag. An initial release uses the full product history. Codex uses
   commits, merged PR context and local Git changes. The script saves drafts
   under `dist/release/<commit>/RELEASE_NOTES.md`. Review the English Markdown,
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

## Verification

The workflow tests the unpacked CLI, Python wheels and npm packages on
Linux x64 and ARM64 (glibc), and macOS Intel and Apple Silicon. Python
and Node use bundled libraries. Rust packages are tested with a standalone
consumer. Java and Go stay in source contract tests.

A draft contains four CLI archives, four crates, four wheels, five npm
archives, the notes, version, manifest and SHA256SUMS. Rust publishes
`codel-lang`, `codel-compiler`, `codel-engine` and `codel` in that order.
npm publishes `@corint/codel-linux-x64`, `@corint/codel-linux-arm64`,
`@corint/codel-darwin-x64` and `@corint/codel-darwin-arm64` before the
main SDK `@corint/codel`. Use `corintai/Codel` as the GitHub source for
all five npm trusted publishers. PyPI receives the platform wheels. After the Rust packages are verified,
PyPI and npm uploads can succeed independently. Both must pass before
finalization.
Registry installation tests must pass before the
workflow exposes the GitHub release.

For a local packaging rehearsal use a fresh output directory. On Linux
install `auditwheel` and `patchelf` in the build environment. Use Node 24
and Python with pip and venv.

```sh
export CODEL_DIST="$(mktemp -d)"
./scripts/package.sh
./scripts/package-bindings.sh
./scripts/release/check-install.sh
cargo package --locked -p codel-lang -p codel-compiler -p codel-engine -p codel
cp target/package/*.crate "$CODEL_DIST/"
./scripts/release/check-rust.sh
```

Check the final assets with `shasum -a 256 -c SHA256SUMS` in the download
directory. Update clients should compare the integer build from
[latest published metadata](https://github.com/corintai/Codel/releases/latest/download/version.json)
with `codel version --json`. Main may contain a pending release.

## FAQ

**What if main changes during review?** Start again from the new green
commit. A non-fast-forward push fails without replacing remote history.

**What if a job fails after the push?** Inspect the failed step, correct
any external configuration, then run `./scripts/release.sh --resume`.
This keeps the original tag, build and notes. A complete draft is reused
and matching registry files are skipped. A different checksum stops the
run. Never replace an uploaded version or move a published tag.

**What if publication tooling needs a fix after an upload?** Keep the tag
and packages intact. Merge only the release scripts, workflow and runbook
fixes into `main`. After CI passes, run
`./scripts/release.sh --resume --use-main-workflow`. This requires a frozen
draft with `SHA256SUMS` and a release environment that permits `main`.
The workflow rechecks both commits and the draft, skips rebuilding and
runs the corrected publication scripts against the original tagged source.

**What if npm is still processing a package?** The workflow waits up to
20 minutes for the runtime packages to appear and checks their integrity
before submitting the SDK. If it times out, confirm that the accepted
versions are visible on npm before resuming to avoid a duplicate upload.

**What if upload stopped before SHA256SUMS?** The workflow checks partial
draft assets against the rebuild before adding missing files. Investigate
any differences before retrying. Registry uploads only begin after the
checksum file and the complete draft are verified.

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-15 | Account for delayed npm processing. |
| 2026-12-15 | Clarify independent PyPI and npm uploads. |
| 2026-12-15 | Document how to resume a verified draft after a publishing fix. |
| 2026-12-15 | Set the initial product version to 0.1.0 for Codel language 0.2. |
| 2026-12-15 | Use the `@corint` npm scope for the SDK and its runtime packages. |
| 2026-12-15 | Document the post-merge release workflow, installation tests and recovery. |
