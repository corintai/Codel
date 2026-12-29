# Codel SDKs

[Rust](rust.md) · [Python](python.md) · [TypeScript](typescript.md) · [Java](java.md) · [Go](go.md)

Use the `demo/` directory from [Run your first decision](../../README.md#run-your-first-decision).
To create it in a new application directory, run `codel init --policy demo`
(or `codel init --root demo` if `codel init --help` lists `--root`).
The SDKs load the generated files directly and do not need the CLI at runtime.

For native calls see the [C ABI](ffi.md). For recording and replay see
[engine behavior](engine.md).

Use `Policy` for a fixed version. For a long-running application, open an
[`Engine`](../architecture.md#snapshots-and-hot-reload) once. Choose
`watch` for local filesystem notifications, `poll` for periodic digest checks
or `manual` (the default) for explicit publication. All five SDKs reuse
unchanged compiled policies and keep the previous snapshot on failure.

Java and Go bindings are available as source. Run these examples from the
**parent directory** of `demo/`. Each loads the policy once and evaluates
two requests. The second argument is the evaluation timestamp in Unix
seconds. Expect approval for 99 and review for 100.

## Resource configuration

For policies that use external providers, supply a trusted `resources.yaml`
or a decoded configuration object. The runtime derives a [Resource Catalog](../runtime/catalog.md#resource-catalog)
from the same configuration.

| SDK | Resource file | In-memory document |
| --- | --- | --- |
| Rust | `ResourceConfig::from_file(path)?` | `ResourceConfig::from_value(&document)?` |
| Python | `Policy(root, resources=path)` | `Policy(root, resources=document)` |
| TypeScript | `Policy.withResources(root, path)` | `Policy.withResources(root, document)` |
| Java | `Policy.withResources(root, path)` | `Policy.withDocument(root, document)` |
| Go | `codel.CompileWithResources(root, path)` | `codel.CompileWithDocument(root, document)` |

In Rust, activate a trusted configuration with `Runtime::from_resources(config, base)?`.
The [C ABI](ffi.md#bundled-resources) accepts either form in the `resources`
field. Update clients and the native library together.

## Policy examples

### Python

Install with `python3 -m pip install corint-codel` in a virtual environment.

```python
from corint_codel import Policy

with Policy("demo") as policy:
    for amount in (99, 100):
        result = policy.execute({"amount": amount}, 1767225600)
        print(amount, result["outcome"])
```

<details>
<summary><strong>TypeScript / Node.js</strong></summary>

Install the SDK with `npm install @corint/codel`. For Node.js ES modules,
use the default import to load the CommonJS package. You can also save
the example as `example.mjs` and run `node example.mjs`.

```typescript
import codel from "@corint/codel"

const policy = new codel.Policy("demo")
try {
  for (const amount of [99, 100]) {
    const result = await policy.executeAsync({ amount }, 1767225600)
    console.log(amount, result.outcome)
  }
} finally {
  policy.close()
}
```

</details>

<details>
<summary><strong>Rust</strong></summary>

From the Cargo project root containing `demo/`, run
`cargo add codel serde_json`. Save this as
`src/main.rs` and run `cargo run`.

```rust
use codel::{Policy, Unbound};
use serde_json::json;
use std::path::Path;

fn main() -> codel::Result<()> {
    let policy = Policy::load(Path::new("demo"), "registry.yaml", "input-schema.yaml")?;
    for amount in [99, 100] {
        let result = policy.execute(json!({"amount": amount}), 1767225600, &Unbound)?;
        println!("{amount} {}", result["outcome"]);
    }
    Ok(())
}
```

</details>

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-22 | Generate the shared starter policy in the application directory. |
| 2026-12-19 | Group the SDK examples by language. |
