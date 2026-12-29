# Codel Go SDK

Use `files, err := codel.Spec()` to read the specification embedded in the
linked native library. Start with `files["versions.json"]` after checking
the error. No policy handle or checkout is required.

Use the [shared native library](ffi.md) for your platform.
Use Go 1.21+ with cgo enabled. Set `CGO_LDFLAGS` to
`-L/path/to/native -Wl,-rpath,/path/to/native`. Import
`github.com/corintai/Codel/packages/codel-sdk-go` and use a local module
replacement before publication. Call `codel.Compile(root, provider)` and
`defer policy.Close()` after checking the error. The callback receives
json.RawMessage and can return ErrStateConflict for confirmed conflicts.
See the [contract test](../../tests/bindings/contract.go).

Use `ExecuteBatch([]any{first, second}, asOf)` for ordered execution.
Receive the decision and error with `result := <-policy.ExecuteAsync(facts, asOf)`
before closing. Keep replay data as `json.RawMessage`.

`ExecuteContext(ctx, facts, asOf)` checks cancellation before issuing
additional calls. Share the context with the provider for in-flight I/O.
Return `context.DeadlineExceeded` or `ErrTransport` for Service failures.
Return `ErrAsOfUnavailable` when the requested historical snapshot is unavailable.

With `ExecuteContext`, independent GETs in an explicit `parallel` group may overlap.
Use a provider that supports concurrent calls. The engine consumes replies in
declaration order. Synchronous ABI callbacks run serially.

## In-memory resource configuration

Pass a `map[string]any` to `CompileWithDocument(root, doc)` or
`OpenWithDocument(root, doc)`. Call `policy.Catalog()` for the JSON snapshot.
Use a trusted document. Reloading policy files retains that document.
To publish a new resource configuration revision, prepare a new handle before switching
requests. The SDK no longer picks up a sibling `resources.yaml` implicitly.

To [check SQL schemas](../runtime/connectors.md#check-sql-schemas)
before loading a policy, call `codel.CheckSQLSchema(path, "")` for all SQL sources
or `codel.CheckSQLSchema(path, "scenario_sqlite")` for one provider. Pass the trusted
resource file path. This check runs only when requested.

See the [catalog contract](../runtime/catalog.md#resource-catalog).

## Snapshots and hot reload

These examples use the [device policy](../../packages/codel-sdk-python/examples/runtime-home/policy/)
and its [in-memory List binding](../../packages/codel-sdk-python/examples/runtime-home/config/resources.yaml).
Run from the checkout root. The engine validates every required resource at load time.

```go
engine, err := codel.OpenWithResources("packages/codel-sdk-python/examples/runtime-home/policy", "packages/codel-sdk-python/examples/runtime-home/config/resources.yaml")
if err != nil { return err }
defer engine.Close()
pinned, err := engine.Snapshot()
if err != nil { return err }
defer pinned.Close()
published, err := engine.Reload()
if err != nil { return err }
fmt.Println(pinned.Revision, published)
```

Call `Reload()` after preparing an update. On failure, the previous version
stays active. Use `OpenWithResources(root, path)` for an explicit runtime.
Read the current version with `engine.Revision()`. Both handles expose the
same execution methods. See [snapshot lifetime](../architecture.md#snapshots-and-hot-reload).

## Automatic reload

The default is `manual`. Use `watch` for filesystem notifications or `poll`
for periodic checks. A failed update leaves the current policy active.
See [automatic reload](../architecture.md#automatic-reload) for
timing, monitored files and status fields.

Pass an optional `ReloadConfig` to the Open functions. Zero-valued timing
fields use the SDK defaults.

```go
engine, err := codel.OpenWithResources("packages/codel-sdk-python/examples/runtime-home/policy", "packages/codel-sdk-python/examples/runtime-home/config/resources.yaml", codel.ReloadConfig{
    Mode: "watch", DebounceMs: 500, PollIntervalMs: 5000,
})
if err != nil { return err }
defer engine.Close()
status, err := engine.ReloadStatus()
if err != nil { return err }
fmt.Println(status.Revision, status.Attempts)
```

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-19 | Centralize the Codel Go SDK reference. |
