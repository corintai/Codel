//! Load a policy and its optional resources as one executable snapshot.
use super::{CompilationCache, Policy, Result, Runtime, RuntimeConfig, RuntimeContext, Value};
use std::{collections::BTreeMap, path::Path};

pub struct Repository {
    pub policy: Policy,
    pub runtime: Runtime,
}

impl Repository {
    /// Pair a compiled policy with a trusted database row or application object.
    /// Return only after the host and the policy both accept this candidate.
    pub fn from_bindings_with(
        policy: Policy,
        base: &Path,
        document: Value,
        validate: impl FnOnce(&Policy, &mut RuntimeConfig, &Value) -> Result<RuntimeContext>,
    ) -> Result<Self> {
        let runtime = Runtime::from_value_with(base, Some(document), |config, view| {
            validate(
                &policy,
                config,
                view.ok_or_else(|| super::err("E_BINDING", "missing bindings"))?,
            )
        })?;
        policy.check_runtime(&runtime)?;
        let policy = policy.with_runtime_actions(&runtime);
        Ok(Self { policy, runtime })
    }

    /// Open a trusted repository without application-specific restrictions.
    pub fn load(root: &Path) -> Result<Self> {
        Self::load_with(root, |_, _, _| Ok(RuntimeContext::default()))
    }

    /// Inspect the compiled policy, typed configuration and optional decoded
    /// bindings.yaml mapping before preparing any connectors.
    pub fn load_with(
        root: &Path,
        validate: impl FnOnce(&Policy, &RuntimeConfig, Option<&Value>) -> Result<RuntimeContext>,
    ) -> Result<Self> {
        CompilationCache::empty().load_with(root, validate)
    }

    /// Resolve a packaged repository without consulting a live bindings file.
    pub fn from_sources_with(
        base: &Path,
        entry: &str,
        input: &str,
        files: &BTreeMap<String, String>,
        validate: impl FnOnce(&Policy, &RuntimeConfig, Option<&Value>) -> Result<RuntimeContext>,
    ) -> Result<Self> {
        CompilationCache::empty().from_sources_with(base, entry, input, files, validate)
    }

    pub(crate) fn bindings(root: &Path) -> Result<Option<String>> {
        match root.join("bindings.yaml").symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            _ => codel_compiler::read(root, "bindings.yaml").map(Some),
        }
    }

    pub(crate) fn prepare(
        base: &Path,
        policy: Policy,
        text: Option<&str>,
        validate: impl FnOnce(&Policy, &RuntimeConfig, Option<&Value>) -> Result<RuntimeContext>,
    ) -> Result<Self> {
        let runtime = Runtime::from_repository(base, text, |config, document| {
            validate(&policy, config, document)
        })?;
        policy.check_runtime(&runtime)?;
        let policy = policy.with_runtime_actions(&runtime);
        Ok(Self { policy, runtime })
    }
}

impl Policy {
    /// Bind the runtime's verified Action signatures before wrapping it in
    /// a closure or driving deferred requests with an asynchronous callback.
    pub fn with_runtime(&self, runtime: &Runtime) -> Result<Self> {
        self.check_runtime(runtime)?;
        Ok(self.clone().with_runtime_actions(runtime))
    }

    // Hosts can wrap the runtime in a callback to stage State writes. Retain
    // the trusted Action types even when that callback only forwards calls.
    pub(crate) fn with_runtime_actions(mut self, runtime: &Runtime) -> Self {
        if let Some(original) = self.1.take() {
            self.0 = original;
        }
        if self.0.all("action").any(|(_, decl)| decl["to"].is_string()) {
            self.1 = Some(self.original().clone());
            runtime.bind_action_types(std::sync::Arc::make_mut(&mut self.0));
        }
        self
    }

    /// Optional local bindings for execution with a caller-selected entry.
    pub fn repository_runtime(&self, root: &Path) -> Result<Option<Runtime>> {
        let Some(text) = Repository::bindings(root)? else {
            return Ok(None);
        };
        let runtime =
            Runtime::from_repository(root, Some(&text), |_, _| Ok(RuntimeContext::default()))?;
        self.check_runtime(&runtime)?;
        Ok(Some(runtime))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_keeps_validated_bindings_even_if_source_is_replaced() {
        let root = std::env::temp_dir().join(format!("codel-repo-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _guard = Cleanup(root.clone());
        std::fs::write(
            root.join("registry.cdl"),
            r#"codel: "0.1"
registry: [{when: "true", pipeline: p}]
pipeline:
  id: p
  name: Example
  decision:
    - default: true
      results: {outcome: PASS}
"#,
        )
        .unwrap();
        std::fs::write(root.join("input-schema.yaml"), "name: demo\nfields: {}\n").unwrap();
        let file = root.join("bindings.yaml");
        Repository::load(&root).unwrap();
        std::fs::write(&file, "{}").unwrap();
        Repository::load_with(&root, |_, _, document| {
            assert!(document.is_some());
            std::fs::write(&file, "unexpected: true").unwrap();
            Ok(RuntimeContext::default())
        })
        .unwrap();
        assert!(Repository::load(&root).is_err());
        std::fs::write(root.join("registry.yaml"), "{}").unwrap();
        assert!(Policy::load_repository(&root).is_err());
    }
}
