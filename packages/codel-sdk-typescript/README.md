# Codel TypeScript SDK

Run `npm install @corint/codel` in a Node.js project. Keep optional
dependencies enabled so npm installs the matching Linux (glibc) or macOS
runtime. For a local build, install the main and host runtime tarballs
from the same build together. Import
`Policy` from `@corint/codel`. The [declarations](index.d.ts) describe the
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
