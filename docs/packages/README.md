# Codel Rust packages

Use the `codel` crate to compile and run decision policies in Rust.

```sh
cargo add codel
```

Load a policy once with `Policy::load` and reuse it across requests. For
hot reload, use `Engine`. The SDK embeds the language specification in
`codel::spec`.

[Getting started](https://github.com/corintai/Codel/blob/main/docs/getting-started.md) · [Rust SDK](https://github.com/corintai/Codel/blob/main/docs/sdk/rust.md) · [Architecture](https://github.com/corintai/Codel/blob/main/docs/architecture.md)

## Crates

| Crate | Responsibility |
|---|---|
| `codel` | Loads, compiles and evaluates policies through the Rust SDK. |
| `codel-lang` | Defines shared types, diagnostics and the expression syntax tree. |
| `codel-compiler` | Resolves imports and checks references, types and control flow. |
| `codel-engine` | Evaluates compiled policies and supports tracing and replay. |
| `codel-runtime` | Resolves trusted resource configuration and builds the Resource Catalog. |
| `codel-connectors` | Connects to SQL, Redis, files and HTTP services. |
| `codel-inference` | Runs models locally or through an HTTP endpoint. |
