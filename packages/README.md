# Codel packages

The five Rust packages build as a standalone workspace. Java, Python and
TypeScript integrations are planned. The last column lists internal dependencies.

| Package | Responsibility | Direct dependencies |
|---|---|---|
| [codel-lang](codel-lang/) | Parsing, syntax tree and shared types | None |
| [codel-compiler](codel-compiler/) | Validation, reference resolution and compilation | `codel-lang` |
| [codel-engine](codel-engine/) | Policy evaluation, provider calls, tracing and replay | `codel-lang` |
| [codel-sdk-rust](codel-sdk-rust/) | Public Rust crate named `codel` | `codel-compiler`, `codel-engine` |
| [codel-cli](codel-cli/) | Command-line interface | Rust SDK |
| [codel-sdk-java](codel-sdk-java/) | Java integration | Rust SDK |
| [codel-sdk-python](codel-sdk-python/) | Python integration | Rust SDK |
| [codel-sdk-typescript](codel-sdk-typescript/) | TypeScript integration | Rust SDK |

## Working on packages

The [root Cargo workspace](../Cargo.toml) lists Rust members explicitly.
Run these checks at the repository root after changing the workspace.

```sh
cargo metadata --format-version 1 --no-deps
cargo test --workspace --locked
```

Each other SDK owns its build and packaging files. Keep implementation
tests with each package. Use the [acceptance cases](../spec/0.2/overall.md#acceptance-cases)
and [scenario catalog](../examples/README.md) to compare behavior across
language bindings. See the [architecture](../docs/architecture.md) for
the integration boundaries.
