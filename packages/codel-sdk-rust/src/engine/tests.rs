use super::*;
use serde_json::json;
use std::{fs, path::PathBuf, sync::Barrier, thread};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "codel-engine-{}-{:?}",
            std::process::id(),
            thread::current().id()
        ));
        fs::create_dir(&root).unwrap();
        fs::write(
            root.join("registry.cdl"),
            r#"codel: "0.1"
import: {pipelines: [p.yaml]}
registry: [{when: "true", pipeline: p}]
"#,
        )
        .unwrap();
        fs::write(root.join("input-schema.yaml"), "name: demo\nfields: {}\n").unwrap();
        let fixture = Self(root);
        fixture.set("PASS");
        fixture
    }
    fn set(&self, outcome: &str) {
        fs::write(self.0.join("p.yaml"), format!("pipeline:\n  id: p\n  name: Example\n  decision:\n    - default: true\n      results: {{outcome: {outcome}}}\n")).unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn changed_import_is_read_once_per_preparation() {
    let root = Fixture::new();
    let mut cache = CompilationCache::empty();
    let input = "name: demo\nfields: {}";
    let read_file = |name: &str| Ok(fs::read_to_string(root.0.join(name)).unwrap());
    let initial = cache.compile("registry.cdl", input, read_file).unwrap();
    root.set("DECLINE");
    let seen = std::cell::RefCell::new(std::collections::BTreeSet::new());
    let changed = cache
        .compile("registry.cdl", input, |name| {
            assert!(seen.borrow_mut().insert(name.to_owned()), "reread {name}");
            read_file(name)
        })
        .unwrap();
    assert_eq!(seen.borrow().len(), 2);
    assert_ne!(initial.revision(), changed.revision());
    assert_eq!(
        changed.execute(json!({}), 0, &crate::Unbound).unwrap()["outcome"],
        "DECLINE"
    );
}

#[test]
fn compilation_follows_imports_and_schema_and_preserves_pins() {
    let fixture = Fixture::new();
    let engine = Engine::open(&fixture.0).unwrap();
    let first = engine.snapshot();
    let unchanged = engine.reload().unwrap();
    assert!(Arc::ptr_eq(&first.policy.0, &unchanged.policy.0));
    fs::remove_file(fixture.0.join("p.yaml")).unwrap();
    assert!(matches!(engine.reload(), Err(ReloadError::Invalid(_))));
    assert!(Arc::ptr_eq(&unchanged, &engine.snapshot()));
    fixture.set("PASS");
    assert!(Arc::ptr_eq(
        &first.policy.0,
        &engine.reload().unwrap().policy.0
    ));
    fixture.set("DECLINE");
    assert_eq!(engine.execute(json!({}), 0).unwrap()["outcome"], "PASS");
    let changed = engine.reload().unwrap();
    assert_ne!(first.revision(), changed.revision());
    assert_eq!(engine.execute(json!({}), 0).unwrap()["outcome"], "DECLINE");
    fs::write(
        fixture.0.join("input-schema.yaml"),
        "name: demo\nfields: {id: {type: STRING, required: true}}\n",
    )
    .unwrap();
    assert_ne!(engine.reload().unwrap().revision(), changed.revision());
    assert!(engine.execute(json!({}), 0).is_err());
    drop(engine);
    assert_eq!(first.execute(json!({}), 0).unwrap()["outcome"], "PASS");
    assert_eq!(changed.execute(json!({}), 0).unwrap()["outcome"], "DECLINE");
}

#[test]
fn readers_continue_while_a_single_writer_prepares() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let gate = Arc::new(Barrier::new(2));
    let worker_gate = gate.clone();
    let counter = AtomicUsize::new(0);
    let engine = Arc::new(
        Engine::with_loader(move |_| {
            let version = counter.fetch_add(1, Ordering::SeqCst);
            if version == 1 {
                worker_gate.wait();
                worker_gate.wait();
            }
            Ok::<_, Error>(version)
        })
        .unwrap(),
    );
    let worker = engine.clone();
    let task = thread::spawn(move || worker.reload());
    gate.wait();
    let pinned = engine.snapshot();
    let other = engine.reload();
    gate.wait();
    assert_eq!(*task.join().unwrap().unwrap(), 1);
    assert_eq!(*pinned, 0);
    assert!(matches!(other, Err(ReloadError::Busy)));
    assert!(matches!(
        engine.reload_if(|active| *active == 0),
        Err(ReloadError::Stale)
    ));
    assert_eq!(*engine.snapshot(), 1);
    assert_eq!(*engine.reload().unwrap(), 2);
}

#[cfg(feature = "runtime")]
#[test]
fn resources_are_prepared_again_on_cache_hit() {
    let fixture = Fixture::new();
    let path = fixture.0.join("resources.yaml");
    fs::write(&path, "{}").unwrap();
    let engine = Engine::builder()
        .repository(&fixture.0)
        .home(&fixture.0)
        .build()
        .unwrap();
    let first = engine.snapshot();
    assert!(first.runtime.is_some());
    let second = engine.reload().unwrap();
    assert!(second.runtime.is_some());
    assert!(Arc::ptr_eq(&first.policy.0, &second.policy.0));
    fs::write(&path, "invalid: true").unwrap();
    assert!(engine.reload().is_err());
    assert!(Arc::ptr_eq(&second, &engine.snapshot()));
}

#[cfg(feature = "runtime")]
#[test]
fn removing_a_required_binding_fails_before_publication() {
    let fixture = Fixture::new();
    fs::write(
        fixture.0.join("registry.cdl"),
        include_str!("../../../../tests/bindings/history/registry.yaml"),
    )
    .unwrap();
    let path = fixture.0.join("resources.yaml");
    fs::write(
        &path,
        r#"provider:
  - id: profiles
    feature_sources:
      scores:
        lookup:
          keys: [id]
        value: {type: NUMBER, description: "Score"}
    type: kv
    driver: redis
    url: redis://127.0.0.1
    key_prefix: 'test:'"#,
    )
    .unwrap();
    let engine = Engine::builder()
        .repository(&fixture.0)
        .home(&fixture.0)
        .build()
        .unwrap();
    let first = engine.snapshot();
    fs::remove_file(path).unwrap();
    assert!(matches!(engine.reload(), Err(ReloadError::Invalid(e)) if e.code == "E_BINDING"));
    assert!(Arc::ptr_eq(&first, &engine.snapshot()));
}

fn wait_until(mut ok: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(6);
    while !ok() {
        assert!(std::time::Instant::now() < deadline, "reload timed out");
        thread::sleep(std::time::Duration::from_millis(15));
    }
}

#[test]
fn watch_detects_atomic_saves_and_ignores_unrelated_edits() {
    let root = Fixture::new();
    let engine = Engine::builder()
        .repository(&root.0)
        .watch()
        .debounce(std::time::Duration::from_millis(60))
        .poll_interval(std::time::Duration::from_secs(60))
        .build()
        .unwrap();
    let pinned = engine.snapshot();
    assert_eq!(engine.reload_status().status, "watching");
    fs::write(root.0.join("unrelated.yaml"), "broken: [").unwrap();
    root.set("PASS");
    thread::sleep(std::time::Duration::from_millis(250));
    assert_eq!(engine.reload_status().attempts, 0);
    let file = root.0.join("p.yaml");
    let tmp = root.0.join("tmp");
    let original = fs::read_to_string(&file).unwrap();
    // An editor can spend longer than the debounce interval writing a
    // partial file. Only the final rename should change the tracked path.
    fs::write(&tmp, "bad: [").unwrap();
    thread::sleep(std::time::Duration::from_millis(180));
    assert_eq!(engine.reload_status().attempts, 0);
    fs::write(&tmp, original.replace("PASS", "DECLINE")).unwrap();
    fs::rename(&tmp, &file).unwrap();
    wait_until(|| engine.revision() != pinned.revision());
    assert_eq!(engine.reload_status().attempts, 1);
    assert_eq!(pinned.execute(json!({}), 0).unwrap()["outcome"], "PASS");
    assert_eq!(engine.execute(json!({}), 0).unwrap()["outcome"], "DECLINE");
    fs::remove_file(&file).unwrap();
    wait_until(|| engine.reload_status().last_reload_success == Some(false));
    assert_eq!(engine.execute(json!({}), 0).unwrap()["outcome"], "DECLINE");
    root.set("PASS");
    wait_until(|| engine.revision() == pinned.revision());
    assert_eq!(engine.reload_status().last_error, None);
    let core = Arc::downgrade(&engine.core);
    let before = std::time::Instant::now();
    drop(engine);
    assert!(core.upgrade().is_none(), "watcher retained the policy");
    assert!(before.elapsed() < std::time::Duration::from_secs(3));
}

#[test]
fn poll_recovers_when_a_missing_new_import_appears() {
    let root = Fixture::new();
    let engine = Engine::builder()
        .repository(&root.0)
        .poll()
        .debounce(std::time::Duration::from_millis(20))
        .poll_interval(std::time::Duration::from_millis(25))
        .build()
        .unwrap();
    let file = root.0.join("registry.cdl");
    let registry = fs::read_to_string(&file).unwrap();
    fs::write(&file, registry.replace("p.yaml", "other.yml")).unwrap();
    wait_until(|| engine.reload_status().last_reload_success == Some(false));
    assert!(engine.reload_status().last_error.is_some());
    fs::rename(root.0.join("p.yaml"), root.0.join("other.yml")).unwrap();
    wait_until(|| engine.reload_status().last_reload_success == Some(true));
    assert_eq!(engine.reload_status().attempts, 2);
    root.set("DECLINE");
    thread::sleep(std::time::Duration::from_millis(160));
    assert_eq!(engine.reload_status().attempts, 2);
}

#[test]
fn manual_never_watches_and_invalid_timing_is_rejected() {
    let root = Fixture::new();
    let engine = Engine::open(&root.0).unwrap();
    root.set("DECLINE");
    assert_eq!(engine.reload_status().mode, ReloadMode::Manual);
    assert_eq!(engine.reload_status().attempts, 0);
    assert!(Engine::builder()
        .repository(&root.0)
        .poll()
        .poll_interval(std::time::Duration::ZERO)
        .build()
        .is_err());
    engine.reload().unwrap();
    assert_eq!(engine.reload_status().attempts, 1);
}

#[cfg(feature = "runtime")]
#[test]
fn external_resources_are_watched_without_recompiling_the_program() {
    let root = Fixture::new();
    let resources = root.0.with_extension("json");
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    let _cleanup = Cleanup(resources.clone());
    fs::write(&resources, "{}").unwrap();
    let engine = Engine::open_files(
        &root.0,
        "registry.yaml",
        "input-schema.yaml",
        Some(&resources),
    )
    .unwrap()
    .with_reload(
        ReloadConfig {
            mode: ReloadMode::Watch,
            debounce_ms: 40,
            poll_interval_ms: 60000,
        },
        root.0.canonicalize().unwrap(),
    )
    .unwrap();
    let first = engine.snapshot();
    fs::write(&resources, "{").unwrap();
    wait_until(|| engine.reload_status().last_reload_success == Some(false));
    assert!(Arc::ptr_eq(&first, &engine.snapshot()));
    fs::write(&resources, "{ }").unwrap();
    wait_until(|| engine.reload_status().last_reload_success == Some(true));
    let current = engine.snapshot();
    assert!(!Arc::ptr_eq(&first, &current));
    assert!(Arc::ptr_eq(&first.policy.0, &current.policy.0));
}

#[test]
fn watch_optional_input_before_its_directory_exists() {
    let fixture = Fixture::new();
    let root = fixture.0.canonicalize().unwrap();
    let source = root.join("policies");
    let config = root.join("config");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&config).unwrap();
    let binding = config.join("demo/resources.yaml");
    let file = binding.clone();
    let engine = Engine::with_loader(move |cache| {
        cache.track_file(&file);
        Ok::<_, std::io::Error>(fs::read_to_string(&file).ok())
    })
    .unwrap()
    .with_reload(
        ReloadConfig {
            mode: ReloadMode::Watch,
            debounce_ms: 40,
            poll_interval_ms: 60_000,
        },
        &source,
    )
    .unwrap();
    assert!(engine.snapshot().is_none());
    assert!(!binding.parent().unwrap().exists());
    fs::create_dir(binding.parent().unwrap()).unwrap();
    fs::write(&binding, "first").unwrap();
    wait_until(|| engine.snapshot().as_deref() == Some("first"));
    fs::write(&binding, "second").unwrap();
    wait_until(|| engine.snapshot().as_deref() == Some("second"));
    fs::remove_file(binding).unwrap();
    wait_until(|| engine.snapshot().is_none());
}
