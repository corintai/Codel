package ai.corint.codel;

import com.google.gson.JsonObject;
import java.nio.file.Path;
import java.util.Map;

/** Reloadable policy repository. Pinned policies have independent lifetimes. */
public final class Engine extends Policy {
    public static final class ReloadConfig {
        public final String mode;
        public final long debounce_ms;
        public final long poll_interval_ms;

        public ReloadConfig(String mode) { this(mode, 500, 5000); }
        public ReloadConfig(String mode, long debounceMs, long pollIntervalMs) {
            this.mode = mode;
            this.debounce_ms = debounceMs;
            this.poll_interval_ms = pollIntervalMs;
        }
    }
    public Engine(Path root) { this(root, (Provider) null); }
    public Engine(Path root, Provider provider) {
        this(root, provider, "registry.yaml", "input-schema.yaml");
    }
    public Engine(Path root, ReloadConfig config) {
        this(root, (Provider) null, "registry.yaml", "input-schema.yaml", config);
    }
    public Engine(Path root, Provider provider, String entry, String input) {
        this(root, provider, entry, input, new ReloadConfig("manual"));
    }
    public Engine(Path root, Provider provider, String entry, String input, ReloadConfig config) {
        super(provider, Map.of("op", "open", "root", root.toString(), "entry", entry, "input", input,
            "host_provider", provider != null, "reload", config));
    }
    private Engine(Path root, Path resources, String entry, String input, ReloadConfig config) {
        super(null, Map.of("op", "open", "root", root.toString(), "entry", entry,
            "input", input, "resources", resources.toString(), "reload", config));
    }
    public static Engine withResources(Path root, Path resources) {
        return withResources(root, resources, "registry.yaml", "input-schema.yaml");
    }
    private Engine(Path root, JsonObject resources) {
        super(null, Map.of("op", "open", "root", root.toString(), "resources", resources));
    }
    public static Engine withDocument(Path root, JsonObject resources) {
        return new Engine(root, resources);
    }
    public static Engine withResources(Path root, Path resources, String entry, String input) {
        return withResources(root, resources, entry, input, new ReloadConfig("manual"));
    }
    public static Engine withResources(Path root, Path resources, String entry, String input, ReloadConfig config) {
        return new Engine(root, resources, entry, input, config);
    }
    public JsonObject reloadStatus() { return operation("reload_status").getAsJsonObject(); }
    public String reload() { return operation("reload").getAsString(); }
    public Policy snapshot() { return pin(); }
}
