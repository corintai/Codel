# Embedded Codel bindings

The Python wheel and the matching npm platform package each contain the
native runtime. Releases ship a self-contained CLI and no separate FFI archive.
For source development, build with `cargo build --release --locked -p codel-ffi`.
Point `CODEL_LIBRARY` at the resulting `libcodel_ffi.so` on Linux or
`libcodel_ffi.dylib` on macOS to override Python and TypeScript discovery or
run the Java binding. Go uses the linker's library path.

A `compile` request with `bindings` loads the [standard runtime](../codel-runtime/README.md)
before allocating a handle. Pass a null callback. On such handles `start` completes
through the runtime and returns `result` directly. For cancellable calls,
`reserve_run` allocates a token for the handle. Pass it as `run` to `start`,
optionally with a shorter `timeout_ms`. Always release it with `interrupt_run`
using the same handle and token. Interrupting prevents further dispatch.
I/O already in progress can still finish.

The [header](include/codel.h) defines a synchronous UTF-8 JSON interface.
An invocation returns one object with either `ok` or `error`. Release it with
`codel_free`. A callback must reply synchronously with `codel_reply` using
`{"ok": value}` or `{"error":"E_PROVIDER"}`. Return `E_STATE_CONFLICT` only
when a State batch was definitively rejected. No exceptions may cross the ABI.
If the requested historical snapshot is unavailable, return
`{"error":"E_AS_OF_UNAVAILABLE"}` through the callback or `resume`.
This stops execution even when the Feature defines a fallback.

| Operation | Input | Successful value |
|---|---|---|
| validate | source | Number of documents validated locally |
| compile | root, optional entry and input filenames, optional trusted bindings path | handle and revision |
| execute | handle, facts, as_of | Decision |
| record | handle, facts, as_of | Record with result, trace and observations |
| replay | handle, record | Reproduced decision without live callbacks |
| close | handle | null |

A `resume` request consumes its pending token once. Supply exactly one
`response` envelope for the current call or a `responses` array for all
remaining calls in declaration order. Each envelope contains either
`ok` or a nonempty string `error`. A malformed request returns `E_SDK`.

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

For resumable execution call `start` with `handle`, `facts` and `as_of`.
The success payload is either `{"result": decision}` or
`{"pending": token, "call": call}`. Perform I/O outside the ABI, then call
`resume` with the same handle, pending token and a `response` object
containing `ok` or `error`. A provider may report `E_TIMEOUT` or
`E_TRANSPORT`. Tokens are single use, handle-scoped and independent of
threads. Call `cancel` with the handle and token to drop a suspended request.
Closing the policy releases all outstanding tokens. Wait before closing
a handle. Cancelling a wait cannot roll back provider calls already in flight.

A pending GET may include a nonempty `siblings` array. Dispatch `call`
followed by the siblings concurrently, then send `responses` in that
order in a single `resume`. Each entry uses the ordinary `ok` or `error`
envelope. A single `response` instead advances to the next member.
Synchronous ABI callbacks stay on the calling thread and run serially.
