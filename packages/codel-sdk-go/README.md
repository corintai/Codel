# Codel Go SDK

Use the [shared native library](../codel-ffi/README.md) for your platform.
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
