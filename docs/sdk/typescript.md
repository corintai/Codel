# Codel TypeScript SDK

The main npm package includes the offline language specification. In Node.js,
use `require.resolve("@corint/codel/spec/versions.json")` to locate its manifest.

Run `npm install @corint/codel` in a Node.js project. Keep optional
dependencies enabled so npm installs the matching Linux (glibc) or macOS
runtime. For a local build, install the main and host runtime tarballs
from the same build together. Import
`Policy` from `@corint/codel`. The [declarations](../../packages/codel-sdk-typescript/index.d.ts) describe the
JSON types. Use synchronous callbacks with synchronous methods. Use `try` and `finally` to close
each handle. See the [Node.js example](../../tests/bindings/contract.js).
Evaluation runs on the calling thread. Use a worker for long-running calls.

Call `executeBatch(requests, asOf)` or `await executeAsync(facts, asOf)`.
Async execution accepts a Promise-returning provider and an optional third
`AbortSignal` argument passed through to the provider. Native work runs off
the event loop. Set the Koffi async stack to at least 2 MiB before native
initialization if the host configures Koffi itself. Provider errors can carry
`code` equal to `E_TIMEOUT` or `E_TRANSPORT`. Use `E_AS_OF_UNAVAILABLE`
when the requested historical snapshot is unavailable. Await outstanding calls
before closing. The returned `CodelRecord` exposes decoded views for inspection.
Store `record.raw` as UTF-8 and pass that string to `replay`. Stringifying
the wrapper produces a JSON string containing the original record.

With `executeAsync`, independent GETs in an explicit `parallel` group may overlap.
Use a provider that supports concurrent calls. The engine consumes replies in
declaration order. Synchronous ABI callbacks run serially.

## In-memory resource configuration

Pass a `ResourceConfig` object to `Policy.withResources(root, document)` or
`Engine.withResources(root, document)`. Both methods also accept a file path.
Omit `resources` when constructing an engine without managed resources.
Passing `null` or `undefined` explicitly as the resource configuration throws
a `TypeError`, including in `checkSqlSchema`. Call `policy.catalog()` for
public contracts.
Use a trusted document. Reloading policy files retains that document.
To publish a new resource configuration revision, prepare a new handle before switching
requests. The SDK no longer picks up a sibling `resources.yaml` implicitly.

To [check SQL schemas](../runtime/connectors.md#check-sql-schemas)
before loading a policy, call `checkSqlSchema(path)` for all SQL sources
or `checkSqlSchema(path, "scenario_sqlite")` for one provider. Pass a trusted
resource file path or object. This check runs only when requested.

See the [catalog contract](../runtime/catalog.md#resource-catalog).

## Snapshots and hot reload

These examples use the [device policy](../../packages/codel-sdk-python/examples/runtime-home/policy/)
and its [in-memory List binding](../../packages/codel-sdk-python/examples/runtime-home/config/resources.yaml).
Run from the checkout root. The engine validates every required resource at load time.

```ts
import { Engine } from '@corint/codel'

const engine = Engine.withResources('packages/codel-sdk-python/examples/runtime-home/policy', 'packages/codel-sdk-python/examples/runtime-home/config/resources.yaml')
try {
  const pinned = engine.snapshot()
  try {
    engine.reload()
    console.log(pinned.revision, engine.revision)
  } finally {
    pinned.close()
  }
} finally {
  engine.close()
}
```

Call `reload()` after preparing an update. It returns the published revision
or throws while keeping the previous snapshot active. Use
`Engine.withResources(root, path)` for an explicit runtime. Both handles support
the execution methods of `Policy`. See [snapshot lifetime](../architecture.md#snapshots-and-hot-reload).

## Automatic reload

The default is `manual`. Use `watch` for filesystem notifications or `poll`
for periodic checks. A failed update leaves the current policy active.
See [automatic reload](../architecture.md#automatic-reload) for
timing, monitored files and status fields.

Pass options as the second argument. The same object accepts `resources` or
`provider` and optional `entry` and `input` paths.

```ts
import { Engine } from '@corint/codel'

const engine = new Engine('packages/codel-sdk-python/examples/runtime-home/policy', {
  resources: 'packages/codel-sdk-python/examples/runtime-home/config/resources.yaml',
  reload: 'watch', debounceMs: 500, pollIntervalMs: 5000
})
try {
  console.log(engine.reloadStatus())
} finally {
  engine.close()
}
```

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-19 | Centralize the Codel TypeScript SDK reference. |
