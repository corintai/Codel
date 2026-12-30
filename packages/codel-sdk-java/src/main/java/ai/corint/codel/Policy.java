package ai.corint.codel;

import com.google.gson.*;
import com.sun.jna.*;
import java.nio.file.Path;
import java.util.Map;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.Executor;
import java.util.concurrent.CompletionStage;
import java.util.concurrent.CompletionException;
import java.util.concurrent.TimeoutException;
import java.util.concurrent.atomic.AtomicLong;
import java.util.function.Function;

/** A compiled policy with synchronous and resumable host calls. */
public class Policy implements AutoCloseable {
    public interface Provider extends Function<JsonObject, JsonElement> {}
    public interface AsyncProvider extends Function<JsonObject, CompletionStage<JsonElement>> {}
    public interface CallbackFn extends Callback {
        void invoke(long context, Pointer call, Pointer sink);
    }
    public interface Api extends Library {
        Pointer codel_invoke(String request, CallbackFn provider, long context);
        void codel_reply(Pointer sink, String response);
        void codel_free(Pointer result);
    }
    public static final class StateConflict extends RuntimeException {}
    public static final class FeatureFreshness extends RuntimeException {}
    public static final class AsOfUnavailable extends RuntimeException {}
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
    private final boolean managed;


    private static String code(Throwable failure) {
        if (failure instanceof CompletionException) failure = failure.getCause();
        if (failure instanceof FeatureFreshness) return "E_FEATURE_FRESHNESS";
        if (failure instanceof AsOfUnavailable) return "E_AS_OF_UNAVAILABLE";
        if (failure instanceof StateConflict) return "E_STATE_CONFLICT";
        if (failure instanceof Diagnostic) {
            JsonObject error = ((Diagnostic) failure).error;
            JsonElement value = error == null ? null : error.get("code");
            if (value == null || !value.isJsonPrimitive()) return "E_PROVIDER";
            String c = value.getAsString();
            if (java.util.Set.of("E_FEATURE_FRESHNESS", "E_AS_OF_UNAVAILABLE", "E_BINDING",
                    "E_EXECUTION_LIMIT", "E_LIST_UNAVAILABLE", "E_TIMEOUT", "E_TRANSPORT",
                    "E_STATE_CONFLICT", "E_STATE_ROUTE", "E_PROVIDER_BUSY").contains(c)) {
                return c;
            }
        }
        if (failure instanceof TimeoutException || failure instanceof java.net.SocketTimeoutException) return "E_TIMEOUT";
        if (failure instanceof java.io.IOException) return "E_TRANSPORT";
        return "E_PROVIDER";
    }

    private static JsonElement request(Map<String, ?> input, Provider provider) {
        CallbackFn cb = (context, call, sink) -> {
            JsonObject response = new JsonObject();
            try {
                response.add("ok", provider.apply(JsonParser.parseString(call.getString(0, "UTF-8")).getAsJsonObject()));
                API.codel_reply(sink, JSON.toJson(response));
            } catch (Throwable ex) {
                API.codel_reply(sink, JSON.toJson(Map.of("error", code(ex))));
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
    public static JsonObject checkSqlSchema(Path resources) {
        return request(Map.of("op", "check_sql_schema", "resources", resources.toString()), null).getAsJsonObject();
    }
    public static JsonObject checkSqlSchema(Path resources, String provider) {
        return request(Map.of("op", "check_sql_schema", "resources", resources.toString(),
                "provider_id", provider), null).getAsJsonObject();
    }
    public Policy(Path root) { this(root, null); }
    public Policy(Path root, Provider provider) {
        this(root, provider, "registry.yaml", "input-schema.yaml");
    }
    public Policy(Path root, Provider provider, String entry, String input) {
        this(provider, Map.of("op", "compile", "root", root.toString(), "entry", entry, "input", input));
    }
    public static Policy withResources(Path root, Path resources) {
        return withResources(root, resources, "registry.yaml", "input-schema.yaml");
    }
    public static Policy withDocument(Path root, JsonObject resources) {
        return new Policy(null, Map.of("op", "compile", "root", root.toString(), "resources", resources));
    }
    public static JsonObject capabilities() {
        return request(Map.of("op", "capabilities"), null).getAsJsonObject();
    }
    public JsonObject inspect() { return operation("inspect").getAsJsonObject(); }
    public JsonObject inspect(String resource) {
        return request(Map.of("op", "inspect", "handle", handle, "resource", resource), null).getAsJsonObject();
    }
    public JsonObject catalog() { return operation("catalog").getAsJsonObject(); }
    public static Policy withResources(Path root, Path resources, String entry, String input) {
        return new Policy(null, Map.of("op", "compile", "root", root.toString(),
            "resources", resources.toString(), "entry", entry, "input", input));
    }
    Policy(Provider provider, Map<String, Object> command) {
        this(provider, request(command, null).getAsJsonObject());
    }
    private Policy(Provider provider, JsonObject result) {
        this.provider = provider;
        this.managed = result.get("managed").getAsBoolean();
        handle = result.get("handle").getAsLong();
    }
    final JsonElement operation(String op) {
        return request(Map.of("op", op, "handle", handle), null);
    }
    final Policy pin() {
        return new Policy(provider, operation("snapshot").getAsJsonObject());
    }
    public final String revision() {
        return operation("revision").getAsString();
    }
    public JsonObject execute(JsonObject facts, long asOf) {
        return request(Map.of("op", "execute", "handle", handle, "facts", facts, "as_of", asOf),
            provider).getAsJsonObject();
    }
    public JsonObject dispatch(JsonObject facts, long asOf, String requestId, String journal) {
        return request(Map.of("op", "dispatch", "handle", handle, "facts", facts, "as_of", asOf,
            "request_id", requestId, "journal", journal), provider).getAsJsonObject();
    }
    public JsonObject recoverActions(String requestId, String journal) {
        return request(Map.of("op", "recover_actions", "handle", handle,
            "request_id", requestId, "journal", journal), provider).getAsJsonObject();
    }
    public JsonObject actionStatus(String journal) {
        return actionStatus(journal, null);
    }
    public JsonObject actionStatus(String journal, String requestId) {
        var req = new java.util.HashMap<String, Object>();
        req.put("op", "action_status");
        req.put("handle", handle);
        req.put("journal", journal);
        if (requestId != null) req.put("request_id", requestId);
        return request(req, null).getAsJsonObject();
    }
    public JsonObject abandonAction(String journal, String requestId) {
        return request(Map.of("op", "abandon_action", "handle", handle,
            "request_id", requestId, "journal", journal), null).getAsJsonObject();
    }
    public JsonArray executeBatch(JsonArray requests, long asOf) {
        return request(Map.of("op", "execute_batch", "handle", handle, "facts", requests, "as_of", asOf),
            provider).getAsJsonArray();
    }
    public CompletableFuture<JsonObject> executeAsync(JsonObject facts, long asOf, Executor executor) {
        if (managed) {
            JsonObject snapshot = facts.deepCopy();
            long run = request(Map.of("op", "reserve_run", "handle", handle), null).getAsLong();
            CompletableFuture<JsonObject> future = new CompletableFuture<>();
            future.whenComplete((v, e) -> request(Map.of("op", "interrupt_run", "handle", handle, "run", run), null));
            try {
                executor.execute(() -> {
                    if (future.isDone()) return;
                    try {
                        JsonObject step = request(Map.of("op", "start", "handle", handle, "run", run,
                            "facts", snapshot, "as_of", asOf), null).getAsJsonObject();
                        future.complete(step.getAsJsonObject("result"));
                    } catch (Throwable e) { future.completeExceptionally(e); }
                });
            } catch (RuntimeException e) { future.completeExceptionally(e); }
            return future;
        }
        if (provider == null) {
            JsonObject snapshot = facts.deepCopy();
            return CompletableFuture.supplyAsync(() -> execute(snapshot, asOf), executor);
        }
        return executeAsync(facts, asOf, executor, call -> CompletableFuture.supplyAsync(() -> provider.apply(call), executor));
    }
    public CompletableFuture<JsonObject> executeAsync(JsonObject facts, long asOf, Executor executor,
                                                       AsyncProvider handler) {
        if (managed) throw new IllegalArgumentException("choose resources or a callback");
        CompletableFuture<JsonObject> result = new CompletableFuture<>();
        class Driver {
            final AtomicLong pending = new AtomicLong();
            void release() {
                long token = pending.getAndSet(0);
                if (token == 0) return;
                try { request(Map.of("op", "cancel", "handle", handle, "pending", token), null); }
                catch (Diagnostic ignored) { /* Already consumed or closed. */ }
            }
            CompletableFuture<JsonObject> invoke(JsonObject call) {
                CompletionStage<JsonElement> reply;
                try { reply = handler.apply(call); }
                catch (RuntimeException ex) { reply = CompletableFuture.failedFuture(ex); }
                return reply.handle((v, error) -> {
                    JsonObject answer = new JsonObject();
                    if (error == null) answer.add("ok", v);
                    else answer.addProperty("error", code(error));
                    return answer;
                }).toCompletableFuture();
            }
            void advance(Map<String, ?> input) {
                try {
                    JsonObject step = request(input, null).getAsJsonObject();
                    if (step.has("result")) {
                        result.complete(step.getAsJsonObject("result"));
                        return;
                    }
                    long token = step.get("pending").getAsLong();
                    pending.set(token);
                    if (result.isDone()) {
                        release();
                        return;
                    }
                    var replies = new java.util.ArrayList<CompletableFuture<JsonObject>>();
                    replies.add(invoke(step.getAsJsonObject("call")));
                    if (step.has("siblings")) {
                        for (JsonElement sibling : step.getAsJsonArray("siblings")) {
                            replies.add(invoke(sibling.getAsJsonObject()));
                        }
                    }
                    CompletableFuture.allOf(replies.toArray(new CompletableFuture<?>[0])).whenComplete((v, error) -> {
                        if (result.isDone()) return;
                        if (error != null) { result.completeExceptionally(error); return; }
                        JsonArray answers = new JsonArray();
                        replies.forEach(reply -> answers.add(reply.join()));
                        boolean batch = replies.size() > 1;
                        try {
                            executor.execute(() -> {
                                if (!result.isDone()) advance(Map.of("op","resume","handle",handle,
                                    "pending",token,batch ? "responses" : "response",batch ? answers : answers.get(0)));
                            });
                        } catch (RuntimeException ex) { result.completeExceptionally(ex); }
                    });
                } catch (Throwable ex) { result.completeExceptionally(ex); }
            }
        }
        JsonObject snapshot = facts.deepCopy();
        Driver driver = new Driver();
        result.whenComplete((v, e) -> { if (e != null) driver.release(); });
        executor.execute(() -> driver.advance(Map.of("op","start","handle",handle,
            "facts",snapshot,"as_of",asOf)));
        return result;
    }
    public JsonObject record(JsonObject facts, long asOf) {
        return request(Map.of("op", "record", "handle", handle, "facts", facts, "as_of", asOf),
            provider).getAsJsonObject();
    }
    /** Return the execution ID, public decision and optional trusted diagnostics. */
    public JsonObject executeResponse(JsonObject facts, long asOf, boolean trace) {
        return request(Map.of("op", "execute_response", "handle", handle, "facts", facts, "as_of", asOf,
            "trace", trace), provider).getAsJsonObject();
    }
    public JsonObject executeResponse(JsonObject facts, long asOf) {
        return executeResponse(facts, asOf, false);
    }
    public JsonObject recordDetailed(JsonObject facts, long asOf) {
        return request(Map.of("op", "record_detailed", "handle", handle, "facts", facts, "as_of", asOf),
            provider).getAsJsonObject();
    }
    public String checkCatalog(JsonObject catalog) {
        return request(Map.of("op", "check_catalog", "handle", handle, "catalog", catalog), null).getAsString();
    }
    public JsonObject simulate(JsonObject record) {
        return request(Map.of("op", "simulate", "handle", handle, "record", record), null).getAsJsonObject();
    }
    public JsonObject simulate(JsonObject record, JsonObject catalog) {
        return request(Map.of("op", "simulate", "handle", handle, "record", record, "catalog", catalog), null).getAsJsonObject();
    }
    public JsonObject replay(JsonObject record, JsonObject catalog) {
        return request(Map.of("op", "replay", "handle", handle, "record", record, "catalog", catalog), null).getAsJsonObject();
    }
    public JsonObject replay(JsonObject record) {
        return request(Map.of("op", "replay", "handle", handle, "record", record), null).getAsJsonObject();
    }
    @Override public void close() { request(Map.of("op", "close", "handle", handle), null); }
}
