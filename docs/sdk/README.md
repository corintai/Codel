# Codel SDKs

[Rust](rust.md) · [Python](python.md) · [TypeScript](typescript.md) · [Java](java.md) · [Go](go.md)

Create the [demo policy](../../README.md#run-your-first-decision) first. For native calls see the [C ABI](ffi.md). For recording and replay see [engine behavior](engine.md).

Use `Policy` for a fixed version. For a long-running application, open an
[`Engine`](../architecture.md#snapshots-and-hot-reload) once. Choose
`watch` for local filesystem notifications, `poll` for periodic digest checks
or `manual` (the default) for explicit publication. All five SDKs reuse
unchanged compiled policies and keep the previous snapshot on failure.

Java and Go bindings are available as source. Run these examples from the directory **containing** `demo/`. Each loads
the policy once and evaluates two requests. The second argument is the
evaluation timestamp in Unix seconds. Expect approval for 99 and review
for 100.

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

Install the SDK with `npm install @corint/codel`. The example also runs as
plain JavaScript in a Node.js ES module.

```typescript
import { Policy } from "@corint/codel"

const policy = new Policy("demo")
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

In a Cargo project, run `cargo add codel serde_json`. Save this as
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
| 2026-12-19 | Group the SDK examples by language. |
