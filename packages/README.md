# Codel packages

The Rust workspace includes a [C ABI](codel-ffi/README.md) shared by four language bindings. The last column lists internal dependencies.

| Package | Responsibility | Direct dependencies |
|---|---|---|
| [codel-lang](codel-lang/) | Parsing, syntax tree and shared types | None |
| [codel-compiler](codel-compiler/) | Validation, reference resolution and compilation | `codel-lang` |
| [codel-engine](codel-engine/) | Policy evaluation, provider calls, tracing and replay | `codel-lang` |
| [codel-connectors](codel-connectors/) | SQL, Redis, HTTP and remote State | `codel-lang`, `codel-engine` |
| [codel-inference](codel-inference/) | HTTP model-service client and local model workers | `codel-lang` |
| [codel-runtime](codel-runtime/README.md) | Trusted resource bindings and freshness | `codel-lang`, `codel-engine`, `codel-connectors`, `codel-inference` |
| [codel-sdk-rust](codel-sdk-rust/) | Public Rust crate named `codel` | `codel-lang`, `codel-compiler`, `codel-engine`, optional `codel-runtime` |
| [codel-cli](codel-cli/) | Command-line interface | Rust SDK |
| [codel-ffi](codel-ffi/) | Shared library and C header | Rust SDK |
| [codel-sdk-go](codel-sdk-go/) | Go integration | C ABI |
| [codel-sdk-java](codel-sdk-java/) | Java integration | C ABI |
| [codel-sdk-python](codel-sdk-python/) | Python integration | C ABI |
| [codel-sdk-typescript](codel-sdk-typescript/) | TypeScript integration | C ABI |

## Working on packages

The [root Cargo workspace](../Cargo.toml) lists Rust members explicitly.
Run these checks at the repository root after changing the workspace.

```sh
cargo metadata --format-version 1 --no-deps
cargo test --workspace --locked
```

Each other SDK owns its build and packaging files. Keep implementation
tests with each package. Use the [acceptance cases](../spec/0.1/overall.md#acceptance-cases)
and [scenario catalog](../examples/README.md) to compare behavior across
language bindings. See the [architecture](../docs/architecture.md) for
the integration boundaries.
