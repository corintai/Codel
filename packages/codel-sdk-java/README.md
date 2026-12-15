# Codel Java SDK

Use the [shared native library](../codel-ffi/README.md) for your platform.
Build with Maven and JDK 11 or later. Include the JAR, JNA and Gson versions
from [pom.xml](pom.xml) in your application. Use
`try (Policy p = new Policy(root, provider)) { ... }` with
`ai.corint.codel.Policy`. The callback receives a Gson JsonObject and returns a
JsonElement. The [contract test](../../tests/bindings/Contract.java) demonstrates
execution, diagnostics and replay.

Use `executeBatch(JsonArray requests, long asOf)` for ordered execution.
`executeAsync(facts, asOf, executor)` returns a CompletableFuture and uses
the supplied executor. Keep the policy open until completion.
