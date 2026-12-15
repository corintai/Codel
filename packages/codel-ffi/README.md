# Embedded Codel bindings

The Python wheel and the matching npm platform package each contain the
native runtime. Releases ship a self-contained CLI and no separate FFI archive.
For source development, build with `cargo build --release --locked -p codel-ffi`.
Point `CODEL_LIBRARY` at the resulting `libcodel_ffi.so` on Linux or
`libcodel_ffi.dylib` on macOS to override Python and TypeScript discovery or
run the Java binding. Go uses the linker's library path.

The [header](include/codel.h) defines a synchronous UTF-8 JSON interface.
An invocation returns one object with either `ok` or `error`. Release it with
`codel_free`. A callback must reply synchronously with `codel_reply` using
`{"ok": value}` or `{"error":"E_PROVIDER"}`. Return `E_STATE_CONFLICT` only
when a State batch was definitively rejected. No exceptions may cross the ABI.

| Operation | Input | Successful value |
|---|---|---|
| validate | source | Number of documents validated locally |
| compile | root, optional entry and input filenames | handle and revision |
| execute | handle, facts, as_of | Decision |
| record | handle, facts, as_of | Record with result, trace and observations |
| replay | handle, record | Reproduced decision without live callbacks |
| close | handle | null |

Pass the operation name in `op` and UTC Unix seconds in `as_of`.
Compilation resolves imports and validates against the selected input contract.
Keep records private. Release handles explicitly. A close invalidates future
calls while evaluations already holding a policy reference may finish.

Run `npm ci --prefix packages/codel-sdk-typescript` followed by
`bash tests/bindings/run.sh` with Rust, Python 3, Node.js, JDK 11+, Maven,
Go with cgo and a C compiler. Build Python and npm packages with
`bash scripts/package-bindings.sh`. Neither script publishes artifacts.

## Async calls, batches and replay

`execute_batch` takes an array of requests in `facts` and returns decisions
in order. Each request has fresh variables and its own State transaction.
Execution stops at the first failure. Earlier writes remain committed.
The evaluation error message includes the zero-based index, such as `batch[1]`.
Avoid retrying an entire batch with side effects. Use per-request execution
when clients need individual recovery or idempotency.

`record_json` returns the serialized Record as a string. The `replay`
operation accepts either a Record object or this string. Keep the original
JSON numeric tokens intact. The binding contract tests write a numeric
record in each language and replay every record through all four SDKs.

The native ABI and provider callbacks are synchronous. Async SDK methods
offload execution to worker threads. Wait for completion before closing
a handle. Cancelling a wait cannot roll back provider calls already in flight.
