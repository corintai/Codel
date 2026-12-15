import ai.corint.codel.Policy;
import com.google.gson.*;
import java.nio.file.*;
import java.util.*;

public class Contract {
    public static void main(String[] args) throws Exception {
        JsonObject facts = JsonParser.parseString(Files.readString(Path.of("tests/bindings/request.json"))).getAsJsonObject();
        try (Policy group = new Policy(Path.of("tests/policies/parallel-table"))) {
            var gate = new java.util.concurrent.CompletableFuture<JsonElement>();
            var in = JsonParser.parseString("{\"amount\":10}").getAsJsonObject();
            var decision = group.executeAsync(in, 0, java.util.concurrent.ForkJoinPool.commonPool(), call -> {
                if (call.getAsJsonObject("args").get("operation").getAsString().equals("credit")) return gate;
                gate.complete(JsonParser.parseString("{\"status\":200,\"body\":{\"score\":750}}"));
                return java.util.concurrent.CompletableFuture.completedFuture(
                    JsonParser.parseString("{\"status\":200,\"body\":{\"monthly\":20000}}"));
            }).get(3, java.util.concurrent.TimeUnit.SECONDS);
            if (decision.getAsJsonObject("set").get("limit").getAsInt() != 500000) throw new AssertionError();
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
            if (!result.equals(p.replay(tape)) || tape.getAsJsonArray("trace").size() == 0
                || !result.equals(JsonParser.parseString("{\"outcome\":\"APPROVE\",\"actions\":[\"QUEUE_REVIEW\"]}"))
                || !calls.equals(List.of("state", "state", "commit", "state", "state", "commit"))) {
                throw new AssertionError();
            }
            JsonArray batch = new JsonArray();
            batch.add(facts);
            batch.add(facts);
            if (!p.executeBatch(batch,0).get(1).equals(result)
                || !p.executeAsync(facts,0,java.util.concurrent.ForkJoinPool.commonPool()).join().equals(result))
                throw new AssertionError("batch or async mismatch");
            JsonObject deferred = p.executeAsync(facts, 0, java.util.concurrent.ForkJoinPool.commonPool(),
                call -> java.util.concurrent.CompletableFuture.supplyAsync(() ->
                    JsonParser.parseString(call.get("kind").getAsString().equals("commit")
                        ? "{\"committed\":true}" : "{\"found\":false}"))).join();
            if (!result.equals(deferred)) throw new AssertionError("deferred result mismatch");
            System.out.println(p.revision);
        }
        String folder = System.getenv("CODEL_TAPES");
        if (folder != null) try (Policy p = new Policy(Path.of("tests/bindings/numeric"))) {
            if (System.getenv("CODEL_VERIFY_TAPES") != null) {
                for (String name : List.of("python","java","node","go")) {
                    JsonObject tape = JsonParser.parseString(Files.readString(Path.of(folder,name+".json"))).getAsJsonObject();
                    if (p.replay(tape).getAsJsonObject("set").get("half").getAsDouble()!=325) throw new AssertionError();
                }
            } else {
                JsonObject input = new JsonObject();
                input.addProperty("amount",650);
                input.addProperty("label","审批");
                Files.writeString(Path.of(folder,"java.json"),p.record(input,0).toString());
            }
        }
    }
}
