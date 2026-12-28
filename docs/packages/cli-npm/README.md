# Codel CLI

Install the command-line tools for [Codel](https://github.com/corintai/Codel).

```sh
npm install -g @corint/codel-cli
codel --version
codel spec --path
codel skill --path
codel init --policy demo
codel test --policy demo
```

The CLI requires macOS or Linux with glibc on x64 or ARM64. Keep optional
dependencies enabled so npm installs the matching prebuilt executable.
No Rust toolchain or postinstall download is required.

The package includes `spec/` and `skills/codel-toolkit/`. Run `codel spec`
to read the offline index or `codel spec --export ./spec` to copy the files.
Agent integration is opt-in. Use `codel skill --link DIR` to link your
agent to `~/.corint/codel/skills/codel-toolkit`. After upgrading, run
`codel skill --path` to refresh both the toolkit and `~/.corint/codel/spec`.

For a global installation, run `codel upgrade --check` to inspect the latest
release and `codel upgrade` to install it through npm. If your CLI predates
this command, run `npm install -g --include=optional @corint/codel-cli@latest`.

For the TypeScript SDK, use [@corint/codel](https://www.npmjs.com/package/@corint/codel).

npm installs Standard with SQLite and HTTP/HTTPS. Run `codel capabilities`
to inspect the connectors. To run all external services, install a
[standalone Full CLI](https://github.com/corintai/Codel/releases) separately.
