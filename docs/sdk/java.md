# Codel Java SDK

Use the [shared native library](ffi.md) for your platform.
Build with Maven and JDK 11 or later. Include the JAR, JNA and Gson versions
from [pom.xml](../../packages/codel-sdk-java/pom.xml) in your application. Use
`try (Policy p = new Policy(root, provider)) { ... }` with
`ai.corint.codel.Policy`. The callback receives a Gson JsonObject and returns a
JsonElement. The [contract test](../../tests/bindings/Contract.java) demonstrates
execution, diagnostics and replay.

The Maven build packages the complete language specification under `spec/`.
Read the manifest with `Policy.class.getResourceAsStream("/spec/versions.json")`.

Use `executeBatch(JsonArray requests, long asOf)` for ordered execution.
`executeAsync(facts, asOf, executor)` returns a CompletableFuture and uses
the supplied executor. Keep the policy open until completion.

The four-argument `executeAsync` overload accepts an `AsyncProvider`
returning a CompletionStage. Complete the stage exceptionally with a
TimeoutException or IOException to classify a Service failure.
If the requested historical snapshot is unavailable, throw
`Policy.AsOfUnavailable` or complete the stage exceptionally with it.

With `executeAsync`, independent GETs in an explicit `parallel` group may overlap.
Use a provider that supports concurrent calls. The engine consumes replies in
declaration order. Synchronous ABI callbacks run serially.

## In-memory resource configuration

Use `Policy.withDocument(root, jsonObject)` or `Engine.withDocument(root, jsonObject)`
with a Gson `JsonObject`. Call `policy.catalog()` for the active provider metadata.
Use a trusted document. Reloading policy files retains that document.
To publish a new resource configuration revision, prepare a new handle before switching
requests. The SDK no longer picks up a sibling `resources.yaml` implicitly.

To [check SQL schemas](../runtime/connectors.md#check-sql-schemas)
before loading a policy, call `Policy.checkSqlSchema(path)` for all SQL sources
or `Policy.checkSqlSchema(path, "scenario_sqlite")` for one provider. Pass the trusted
resource file path. This check runs only when requested.

See the [catalog contract](../runtime/catalog.md#resource-catalog).

## Snapshots and hot reload

These examples use the [device policy](../../packages/codel-sdk-python/examples/runtime-home/policy/)
and its [in-memory List binding](../../packages/codel-sdk-python/examples/runtime-home/config/resources.yaml).
Run from the checkout root. The engine validates every required resource at load time.

```java
import ai.corint.codel.Engine;
import ai.corint.codel.Policy;
import java.nio.file.Path;

try (Engine engine = Engine.withResources(
        Path.of("packages/codel-sdk-python/examples/runtime-home/policy"),
        Path.of("packages/codel-sdk-python/examples/runtime-home/config/resources.yaml"));
     Policy pinned = engine.snapshot()) {
    String published = engine.reload();
    System.out.println(pinned.revision() + " -> " + engine.revision());
}
```

Call `reload()` after preparing an update. On `Policy.Diagnostic`, the previous
version stays active. Use `Engine.withResources(root, path)` for an explicit runtime.
Read the revision of either handle with `revision()`.
See [snapshot lifetime](../architecture.md#snapshots-and-hot-reload).

## Automatic reload

The default is `manual`. Use `watch` for filesystem notifications or `poll`
for periodic checks. A failed update leaves the current policy active.
See [automatic reload](../architecture.md#automatic-reload) for
timing, monitored files and status fields.

The two durations in `ReloadConfig` are debounce and polling interval in
milliseconds. `reloadStatus()` returns a Gson `JsonObject`.

```java
var config = new Engine.ReloadConfig("watch", 500, 5000);
try (Engine engine = Engine.withResources(
        Path.of("packages/codel-sdk-python/examples/runtime-home/policy"),
        Path.of("packages/codel-sdk-python/examples/runtime-home/config/resources.yaml"),
        "registry.yaml", "input-schema.yaml", config)) {
    System.out.println(engine.reloadStatus());
}
```

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-19 | Centralize the Codel Java SDK reference. |
