# Codel packages

See the [architecture](../docs/architecture.md#scope) for responsibilities and the
[SDK guides](../docs/sdk/README.md) for integration. Inspect direct internal dependencies from the repository root.

```sh
cargo tree -p codel-runtime --edges normal --depth 1
cargo metadata --format-version 1 --no-deps
```
