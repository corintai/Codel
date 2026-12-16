# Codel Java SDK

Use the [shared native library](../codel-ffi/README.md) for your platform.
Build with Maven and JDK 11 or later. Include the JAR, JNA and Gson versions
from [pom.xml](pom.xml) in your application. Use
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

## Snapshots and hot reload

```java
import ai.corint.codel.Engine;
import ai.corint.codel.Policy;
import java.nio.file.Path;

try (Engine engine = new Engine(Path.of("examples/risk/risk-pricing"));
     Policy pinned = engine.snapshot()) {
    String published = engine.reload();
    System.out.println(pinned.revision() + " -> " + engine.revision());
}
```

Call `reload()` after preparing an update. On `Policy.Diagnostic`, the previous
version stays active. Use `Engine.withBindings(root, path)` for an explicit runtime.
Read the revision of either handle with `revision()`.
See [snapshot lifetime](../../docs/architecture.md#snapshots-and-hot-reload).

## Automatic reload

The default is `manual`. Use `watch` for filesystem notifications or `poll`
for periodic checks. A failed update leaves the current policy active.
See [automatic reload](../../docs/architecture.md#automatic-reload) for
timing, monitored files and status fields.

The two durations in `ReloadConfig` are debounce and polling interval in
milliseconds. `reloadStatus()` returns a Gson `JsonObject`.

```java
var config = new Engine.ReloadConfig("watch", 500, 5000);
try (Engine engine = new Engine(Path.of("examples/risk/risk-pricing"), config)) {
    System.out.println(engine.reloadStatus());
}
```
