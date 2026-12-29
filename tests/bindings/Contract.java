import ai.corint.codel.Policy;
import ai.corint.codel.Engine;
import com.google.gson.*;
import java.nio.file.*;
import java.util.*;

public class Contract {
    public static void main(String[] args) throws Exception {
        try (var windows = new Policy(Path.of("examples/policies/fraud"))) {
            var minute = windows.inspect("feature.declines_10m").getAsJsonObject("node");
            var month = windows.inspect("feature.payment_amount_previous_month").getAsJsonObject("node")
                    .getAsJsonObject("definition").getAsJsonObject("window");
            if (minute.get("window_seconds").getAsLong() != 600 ||
                    !month.get("calendar").getAsString().equals("1mo") || month.get("include_current").getAsBoolean())
                throw new AssertionError("aggregate windows");
        }
        var policyRoot = Path.of("packages/codel-sdk-python/examples/runtime-home/policy");
        var doc = JsonParser.parseString(Files.readString(Path.of("tests/bindings/devices.json"))).getAsJsonObject();
        try (Policy fixed = Policy.withDocument(policyRoot, doc);
             Engine live = Engine.withDocument(policyRoot, doc)) {
            var request = new JsonObject();
            request.addProperty("device", "device-7");
            if (Policy.capabilities().get("catalog_version").getAsInt() != 12 ||
                    !fixed.inspect("pipeline.screen").getAsJsonArray("impact").contains(new JsonPrimitive("registry.0")))
                throw new AssertionError("policy inspection");
            var catalog = live.catalog();
            if (!catalog.getAsJsonObject("lists").has("flagged_devices"))
                throw new AssertionError("empty list Catalog");
            var detailed = fixed.recordDetailed(request, 0);
            var pinnedRecord = detailed.getAsJsonObject("record");
            if (!"screen".equals(detailed.getAsJsonObject("details").getAsJsonObject("pipeline").get("id").getAsString())
                    || !pinnedRecord.get("observations").equals(fixed.record(request, 0).get("observations")))
                throw new AssertionError("managed detailed record");
            pinnedRecord.add("catalog_revision", live.catalog().get("revision"));
            if (!fixed.replay(pinnedRecord, live.catalog()).get("outcome").getAsString().equals("REVIEW"))
                throw new AssertionError("catalog replay");
            try {
                fixed.replay(pinnedRecord);
                throw new AssertionError("missing Catalog");
            } catch (RuntimeException expected) {
                if (!expected.getMessage().contains("E_REPLAY")) throw expected;
            }
            if (!fixed.simulate(pinnedRecord, catalog).equals(pinnedRecord.getAsJsonObject("result").get("Ok")))
                throw new AssertionError("catalog simulation");
            try {
                fixed.simulate(pinnedRecord);
                throw new AssertionError("simulation requires the original Catalog");
            } catch (RuntimeException expected) {
                if (!expected.getMessage().contains("E_INCOMPARABLE")) throw expected;
            }
            var observations = pinnedRecord.getAsJsonArray("observations");
            var conflict = observations.get(0).getAsJsonObject().deepCopy();
            conflict.getAsJsonObject("response").addProperty("Ok", false);
            observations.add(conflict);
            try {
                fixed.simulate(pinnedRecord, catalog);
                throw new AssertionError("accepted ambiguous evidence");
            } catch (RuntimeException expected) {
                if (!expected.getMessage().contains("E_INCOMPARABLE")
                        || !expected.getMessage().contains("ambiguous_observation")) throw expected;
            }
            if (!fixed.checkCatalog(live.catalog()).equals(fixed.catalog().get("revision").getAsString()) ||
                    !fixed.catalog().equals(live.catalog()) ||
                    !"REVIEW".equals(live.execute(request, 0).get("outcome").getAsString()))
                throw new AssertionError("in-memory resources");
        }
        try (var manifest = Contract.class.getResourceAsStream("/spec/versions.json")) {
            if (manifest == null || !Arrays.equals(manifest.readAllBytes(),
                    Files.readAllBytes(Path.of("spec/versions.json")))) {
                throw new AssertionError("missing or incorrect bundled spec");
            }
        }
        if (System.getenv("CODEL_RELOAD") != null) {
            Path root = Path.of(System.getenv("CODEL_RELOAD"));
            Path source = root.resolve("registry.cdl");
            String original = Files.readString(source);
            Policy pinned;
            try (Engine engine = new Engine(root)) {
                pinned = engine.snapshot();
                if (!engine.reload().equals(pinned.revision())) throw new AssertionError("unchanged revision");
                Files.writeString(source, "invalid: [");
                try {
                    engine.reload();
                    throw new AssertionError("invalid reload succeeded");
                } catch (Policy.Diagnostic expected) {
                    if (!engine.revision().equals(pinned.revision()) ||
                        !"PASS".equals(engine.execute(new JsonObject(), 0).get("outcome").getAsString()))
                        throw new AssertionError("lost snapshot");
                }
                Files.writeString(source, original.replace("PASS", "DECLINE"));
                if (!engine.reload().equals(engine.revision()) || engine.revision().equals(pinned.revision()) ||
                    !"DECLINE".equals(engine.execute(new JsonObject(), 0).get("outcome").getAsString()))
                    throw new AssertionError("reload");
            }
            try (pinned) {
                if (!"PASS".equals(pinned.execute(new JsonObject(), 0).get("outcome").getAsString()))
                    throw new AssertionError("pin");
            }
            Files.writeString(source, original);
            for (String mode : List.of("watch", "poll")) {
                try (Engine live = new Engine(root, new Engine.ReloadConfig(mode, 30, 50))) {
                    if (!mode.equals(live.reloadStatus().get("mode").getAsString())) throw new AssertionError("mode");
                    Files.writeString(source, original.replace("PASS", "DECLINE"));
                    long deadline = System.nanoTime() + 6_000_000_000L;
                    while (!new JsonPrimitive(true).equals(live.reloadStatus().get("last_reload_success"))) {
                        if (System.nanoTime() >= deadline) throw new AssertionError(live.reloadStatus());
                        Thread.sleep(20);
                    }
                    if (!"DECLINE".equals(live.execute(new JsonObject(), 0).get("outcome").getAsString()))
                        throw new AssertionError("automatic reload");
                }
                Files.writeString(source, original);
            }
        }
        if (System.getenv("CODEL_TEST_RESOURCES") != null) {
            var path = Path.of(System.getenv("CODEL_TEST_RESOURCES"));
            var schema = Policy.checkSqlSchema(path);
            var provider = schema.getAsJsonArray("checked").get(0).getAsString();
            if (!schema.equals(Policy.checkSqlSchema(path, provider)))
                throw new AssertionError("SQL schema selection");
            try (Engine bound = Engine.withResources(Path.of("tests/bindings/runtime"), Path.of(System.getenv("CODEL_TEST_RESOURCES")))) {
                if (!bound.reload().equals(bound.revision())) throw new AssertionError("bound reload");
                JsonObject input = new JsonObject();
                input.addProperty("user_id", "alice");
                var value = bound.execute(input, 120);
                var tape = bound.record(input, 120);
                var saved = bound.recordDetailed(input, 120).getAsJsonObject("record");
                var evidence = saved.getAsJsonArray("evidence");
                var freshness = saved.getAsJsonObject("feature_freshness");
                if (evidence.size() != 1 ||
                    !"transaction_count_5m".equals(evidence.get(0).getAsJsonObject().get("id").getAsString()) ||
                    freshness.getAsJsonObject("transaction_count_5m").get("watermark").getAsInt() != 115 ||
                    !evidence.equals(tape.get("evidence")) || !freshness.equals(tape.get("feature_freshness")) ||
                    !bound.replay(saved).equals(value))
                    throw new AssertionError("managed lookup evidence");
                if (System.getenv("CODEL_TAPES") != null) {
                    String journal = Path.of(System.getenv("CODEL_TAPES"), "actions.sqlite").toString();
                    var report = bound.dispatch(input, 120, "rq_shared", journal);
                    if (!"rq_shared".equals(report.get("request_id").getAsString()) ||
                        !value.equals(report.get("decision")) ||
                        !report.equals(bound.recoverActions("rq_shared", journal)) ||
                        !report.equals(bound.actionStatus(journal, "rq_shared")))
                        throw new AssertionError("request ID replay");
                }
                if (value.getAsJsonObject("set").get("count").getAsInt() != 12 ||
                    !value.equals(bound.executeAsync(input, 120, java.util.concurrent.ForkJoinPool.commonPool()).join()))
                    throw new AssertionError("native lookup");
            }
        }
        var expected = JsonParser.parseString(Files.readString(Path.of("tests/bindings/expected.json"))).getAsJsonObject();
        JsonObject facts = JsonParser.parseString(Files.readString(Path.of("tests/bindings/request.json"))).getAsJsonObject();
        try (Policy group = new Policy(Path.of("tests/policies/parallel-table"))) {
            var gate = new java.util.concurrent.CompletableFuture<Void>();
            var entered = new java.util.concurrent.atomic.AtomicInteger();
            var in = JsonParser.parseString("{\"amount\":10}").getAsJsonObject();
            var decision = group.executeAsync(in, 0, java.util.concurrent.ForkJoinPool.commonPool(), call -> {
                boolean credit = call.getAsJsonObject("args").get("operation").getAsString().equals("credit");
                if (entered.incrementAndGet() == 2) gate.complete(null);
                return gate.thenApply(ignored -> JsonParser.parseString(credit
                    ? "{\"status\":200,\"body\":{\"score\":750}}"
                    : "{\"status\":200,\"body\":{\"monthly\":20000}}"));
            }).get(3, java.util.concurrent.TimeUnit.SECONDS);
            if (!decision.equals(expected.get("parallel"))) throw new AssertionError();
        }
        try (Policy history = new Policy(Path.of("tests/bindings/history"), call -> {
            throw new Policy.AsOfUnavailable();
        })) {
            for (boolean async : List.of(false, true)) {
                try {
                    if (async) history.executeAsync(new JsonObject(), 0, java.util.concurrent.ForkJoinPool.commonPool()).join();
                    else history.execute(new JsonObject(), 0);
                    throw new AssertionError("historical failure produced a decision");
                } catch (Policy.Diagnostic | java.util.concurrent.CompletionException e) {
                    var failure = e instanceof Policy.Diagnostic ? e : e.getCause();
                    if (!(failure instanceof Policy.Diagnostic)
                        || !((Policy.Diagnostic) failure).error.get("code").getAsString().equals("E_AS_OF_UNAVAILABLE")) throw e;
                }
            }
        }
        List<String> calls = new ArrayList<>();
        try (Policy p = new Policy(Path.of("tests/policies/case-review"), call -> {
            String kind = call.get("kind").getAsString();
            calls.add(kind);
            return JsonParser.parseString(kind.equals("commit") ? "{\"committed\":true}" : "{\"found\":false}");
        })) {
            try {
                p.execute(new JsonObject(), 0);
                throw new AssertionError();
            } catch (Policy.Diagnostic e) {
                if (!e.error.get("code").getAsString().equals("E_INPUT_SCHEMA")) throw e;
            }
            JsonObject result = p.execute(facts, 0);
            JsonObject tape = p.record(facts, 0);
            if (!result.equals(p.replay(tape)) || !result.equals(p.simulate(tape)) || tape.getAsJsonArray("trace").size() == 0
                || !result.equals(JsonParser.parseString("{\"outcome\":\"APPROVE\",\"actions\":[{\"action\":\"QUEUE_REVIEW\"}]}"))
                || !calls.equals(List.of("state", "state", "commit", "state", "state", "commit"))) {
                throw new AssertionError();
            }
            JsonArray batch = new JsonArray();
            batch.add(facts);
            batch.add(facts);
            if (!p.executeBatch(batch,0).get(1).equals(result)
                || !p.executeAsync(facts,0,java.util.concurrent.ForkJoinPool.commonPool()).join().equals(result))
                throw new AssertionError("batch or async mismatch");
            batch.set(1, new JsonObject());
            try {
                p.executeBatch(batch, 0);
                throw new AssertionError("invalid batch passed");
            } catch (Policy.Diagnostic e) {
                if (!e.error.get("code").equals(expected.get("batchError"))
                    || !e.error.get("message").getAsString().startsWith("batch[1] ")) throw e;
            }
            JsonObject deferred = p.executeAsync(facts, 0, java.util.concurrent.ForkJoinPool.commonPool(),
                call -> java.util.concurrent.CompletableFuture.supplyAsync(() ->
                    JsonParser.parseString(call.get("kind").getAsString().equals("commit")
                        ? "{\"committed\":true}" : "{\"found\":false}"))).join();
            if (!result.equals(deferred)) throw new AssertionError("deferred result mismatch");
            System.out.println(p.revision());
        }
        var attempts = new java.util.concurrent.atomic.AtomicInteger();
        try (Policy lost = new Policy(Path.of("tests/policies/case-review"), call -> {
            if (call.get("kind").getAsString().equals("commit")) {
                attempts.incrementAndGet();
                throw new java.util.concurrent.CompletionException(new java.util.concurrent.TimeoutException());
            }
            return JsonParser.parseString("{\"found\":false}");
        })) {
            var failed = lost.record(facts, 0);
            try {
                lost.replay(failed);
                throw new AssertionError("uncertain commit released decision");
            } catch (Policy.Diagnostic e) {
                if (!e.error.get("code").equals(expected.get("unknownCommit"))
                    || !e.error.get("message").getAsString().contains("commit outcome unknown")) throw e;
            }
            if (attempts.get() != 1) throw new AssertionError("repeated commit");
        }
        String folder = System.getenv("CODEL_TAPES");
        if (folder != null) try (Policy calendar = new Policy(Path.of("tests/bindings/calendar"))) {
            var tape = JsonParser.parseString(Files.readString(Path.of(folder, "calendar.json"))).getAsJsonObject();
            var answer = tape.getAsJsonObject("result").get("Ok");
            if (!calendar.replay(tape).equals(answer) || !calendar.simulate(tape).equals(answer))
                throw new AssertionError("cross-zone calendar replay or simulation");
        }
        if (folder != null) try (Policy p = new Policy(Path.of("tests/bindings/numeric"))) {
            if (System.getenv("CODEL_VERIFY_TAPES") != null) {
                for (String name : List.of("python","java","node","go")) {
                    JsonObject tape = JsonParser.parseString(Files.readString(Path.of(folder,name+".json"))).getAsJsonObject();
                    if (!p.replay(tape).equals(expected.get("numeric")) || !p.simulate(tape).equals(expected.get("numeric")))
                        throw new AssertionError();
                }
            } else {
                JsonObject input = new JsonObject();
                input.addProperty("amount",650);
                input.addProperty("label","审批");
                JsonObject detailed = p.recordDetailed(input, 0);
                if (!detailed.getAsJsonObject("details").has("pipeline") ||
                    !p.replay(detailed.getAsJsonObject("record")).equals(expected.get("numeric")))
                    throw new AssertionError("invalid detailed record");
                Files.writeString(Path.of(folder,"java.json"),p.record(input,0).toString());
            }
        }
    }
}
