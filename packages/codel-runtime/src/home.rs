//! The standalone configuration root. Embedded applications opt into discovery.
use super::*;
use std::{env, path::PathBuf};

#[derive(Clone, Debug)]
pub struct RuntimeHome(PathBuf);

impl RuntimeHome {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self(root.into())
    }

    /// An explicit root wins over CODEL_HOME and the user's default directory.
    /// Never fall back to the current policy directory.
    pub fn resolve(root: Option<PathBuf>) -> Result<Self> {
        if let Some(path) = root {
            return Ok(Self::new(path));
        }
        if let Some(path) = env::var_os("CODEL_HOME") {
            let path = PathBuf::from(path);
            if !path.is_absolute() {
                return Err(err("E_BINDING", "CODEL_HOME must be an absolute directory"));
            }
            return Ok(Self(path));
        }
        env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|home| home.is_absolute())
            .map(|home| Self(home.join(".corint/codel")))
            .ok_or_else(|| err("E_BINDING", "supply a runtime home or set CODEL_HOME"))
    }

    pub fn root(&self) -> &Path {
        &self.0
    }

    /// Location of the trusted resource configuration in this home.
    pub fn resources_path(&self) -> PathBuf {
        self.0.join("resources.yaml")
    }

    /// Decode resources.yaml without activating providers.
    pub fn resources(&self) -> Result<ResourceConfig> {
        ResourceConfig::from_file(&self.resources_path())
    }

    pub fn load(&self) -> Result<Runtime> {
        Runtime::load(&self.resources_path())
    }
}
