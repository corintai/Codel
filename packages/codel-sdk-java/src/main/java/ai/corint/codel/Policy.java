package ai.corint.codel;

import com.google.gson.*;
import com.sun.jna.*;
import java.nio.file.Path;
import java.util.Map;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.Executor;
import java.util.function.Function;

/** A compiled policy. All calls and provider callbacks are synchronous. */
public final class Policy implements AutoCloseable {
    public interface Provider extends Function<JsonObject, JsonElement> {}
    public interface CallbackFn extends Callback {
        void invoke(long context, Pointer call, Pointer sink);
    }
    public interface Api extends Library {
        Pointer codel_invoke(String request, CallbackFn provider, long context);
        void codel_reply(Pointer sink, String response);
        void codel_free(Pointer result);
    }
    public static final class StateConflict extends RuntimeException {}
    public static final class Diagnostic extends RuntimeException {
        public final JsonObject error;
        Diagnostic(JsonObject error) {
            super(error.toString());
            this.error = error;
        }
    }
    private static final Api API = Native.load(System.getenv().getOrDefault("CODEL_LIBRARY", "codel_ffi"),
        Api.class, Map.of(Library.OPTION_STRING_ENCODING, "UTF-8"));
    private static final Gson JSON = new GsonBuilder().serializeNulls().create();
    private final long handle;
    private final Provider provider;
    public final String revision;

    private static JsonElement request(Map<String, ?> input, Provider provider) {
        CallbackFn cb = (context, call, sink) -> {
            JsonObject response = new JsonObject();
            try {
                response.add("ok", provider.apply(JsonParser.parseString(call.getString(0, "UTF-8")).getAsJsonObject()));
                API.codel_reply(sink, JSON.toJson(response));
            } catch (StateConflict ex) {
                API.codel_reply(sink, "{\"error\":\"E_STATE_CONFLICT\"}");
            } catch (Throwable ex) {
                API.codel_reply(sink, "{\"error\":\"E_PROVIDER\"}");
            }
        };
        Pointer ptr = API.codel_invoke(JSON.toJson(input), provider == null ? null : cb, 0);
        try {
            JsonObject result = JsonParser.parseString(ptr.getString(0, "UTF-8")).getAsJsonObject();
            if (result.has("error")) throw new Diagnostic(result.getAsJsonObject("error"));
            return result.get("ok");
        } finally {
            API.codel_free(ptr);
        }
    }
    public static int validate(String source) {
        return request(Map.of("op", "validate", "source", source), null).getAsInt();
    }
    public Policy(Path root) { this(root, null); }
    public Policy(Path root, Provider provider) {
        this(root, provider, "registry.yaml", "input-schema.yaml");
    }
    public Policy(Path root, Provider provider, String entry, String input) {
        this.provider = provider;
        JsonObject result = request(Map.of("op", "compile", "root", root.toString(),
            "entry", entry, "input", input), null).getAsJsonObject();
        handle = result.get("handle").getAsLong();
        revision = result.get("revision").getAsString();
    }
    public JsonObject execute(JsonObject facts, long asOf) {
        return request(Map.of("op", "execute", "handle", handle, "facts", facts, "as_of", asOf),
            provider).getAsJsonObject();
    }
    public JsonArray executeBatch(JsonArray requests, long asOf) {
        return request(Map.of("op", "execute_batch", "handle", handle, "facts", requests, "as_of", asOf),
            provider).getAsJsonArray();
    }
    public CompletableFuture<JsonObject> executeAsync(JsonObject facts, long asOf, Executor executor) {
        JsonObject snapshot = facts.deepCopy();
        return CompletableFuture.supplyAsync(() -> execute(snapshot, asOf), executor);
    }
    public JsonObject record(JsonObject facts, long asOf) {
        return request(Map.of("op", "record", "handle", handle, "facts", facts, "as_of", asOf),
            provider).getAsJsonObject();
    }
    public JsonObject replay(JsonObject record) {
        return request(Map.of("op", "replay", "handle", handle, "record", record), null).getAsJsonObject();
    }
    @Override public void close() { request(Map.of("op", "close", "handle", handle), null); }
}
