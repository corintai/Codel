# Codel TypeScript SDK

Use the [shared native library](../codel-ffi/README.md) for your platform.
Install the npm tarball from `dist/` into a Node.js project. Import
`Policy` from `@corintai/codel`. The [declarations](index.d.ts) describe the
JSON types. Callbacks must be synchronous. Use `try` and `finally` to close
each handle. See the [Node.js example](../../tests/bindings/contract.js).
Evaluation runs on the calling thread. Use a worker for long-running calls.

Call `executeBatch(requests, asOf)` or `await executeAsync(facts, asOf)`.
Koffi dispatches the async evaluation off the main thread. Provider callbacks
still run synchronously on the JavaScript thread. Await outstanding calls
before closing. The returned `CodelRecord` exposes decoded views for inspection.
Store `record.raw` as UTF-8 and pass that string to `replay`. Stringifying
the wrapper produces a JSON string containing the original record.
