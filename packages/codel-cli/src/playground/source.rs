use super::*;
use std::{fs, io::Cursor};

pub(super) fn extract(path: &Path) -> Result<()> {
    ensure!(!path.is_symlink(), "destination is a symbolic link");
    fs::create_dir_all(path)?;
    ensure!(
        path.read_dir()?.next().is_none(),
        "destination must be empty"
    );
    unpack(path, include_bytes!("../../assets/examples.zip"))
}
pub(super) fn unpack(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes))?;
    for i in 0..zip.len() {
        let mut file = zip.by_index(i)?;
        let target = path.join(file.enclosed_name().context("invalid bundle path")?);
        fs::create_dir_all(target.parent().unwrap())?;
        let mut out = fs::File::create_new(target)?;
        std::io::copy(&mut file, &mut out)?;
    }
    Ok(())
}

pub(super) struct Source {
    pub options: Options,
    root: PathBuf,
    single: bool,
    _temp: Option<tempfile::TempDir>,
    pub origin: &'static str,
}

impl Source {
    pub fn discover(options: Options) -> Result<Self> {
        let mut root = options
            .policy
            .clone()
            .or(options.repo.clone())
            .unwrap_or_else(|| PathBuf::from("."));
        let exists = |p: &str| root.join(p).symlink_metadata().is_ok();
        let single = options.policy.is_some()
            || options.entry.is_some()
            || options.input.is_some()
            || options.catalog.is_some()
            || options.fixture.is_some()
            || options.bindings.is_some();
        let registry = ["registry.yaml", "registry.yml", "registry.cdl"]
            .into_iter()
            .any(exists);
        let repo = exists("policies") || exists("config");
        let mut temp = None;
        let (origin, single) = if single {
            ("policy", true)
        } else if options.repo.is_some() {
            ("repository", false)
        } else if options.examples || !(registry || exists("input-schema.yaml") || repo) {
            let dir = tempfile::tempdir()?;
            root = dir.path().to_owned();
            extract(&root)?;
            temp = Some(dir);
            ("examples", false)
        } else {
            ensure!(
                !(repo && (registry || exists("input-schema.yaml"))),
                "ambiguous project: select --policy or --repo"
            );
            if repo {
                ("repository", false)
            } else {
                ("policy", true)
            }
        };
        ensure!(
            root.is_dir() && !root.is_symlink(),
            "invalid directory {}",
            root.display()
        );
        Ok(Self {
            options,
            root: root.canonicalize()?,
            single,
            _temp: temp,
            origin,
        })
    }

    pub fn load(&self) -> Result<project::Project> {
        let options = &self.options;
        let root = &self.root;
        ensure!(!root.is_symlink() && root.is_dir(), "invalid project root");
        let mut sets = BTreeMap::new();
        if self.single {
            let entry = match &options.entry {
                Some(s) => s.clone(),
                None => Policy::repository_entry(root)
                    .context("select a unique Registry with --entry")?
                    .into(),
            };
            let paths = codel::PolicySetPaths {
                directory: root.clone(),
                entry,
                bindings: options.bindings.clone(),
                config: root.clone(),
                tests: root.clone(),
            };
            sets.insert("policy".into(), project::Set::load(&paths, options)?);
        } else {
            for (id, paths) in codel::PolicyRepository::open(root)?.policy_sets {
                sets.insert(
                    id.clone(),
                    project::Set::load(&paths, options).with_context(|| id)?,
                );
            }
        }
        ensure!(!sets.is_empty(), "no policy sets");
        let mut project = project::Project::new(self.origin, sets)?;
        project.info["capabilities"]["canSimulate"] =
            json!(self.origin == "examples" && !options.offline_only);
        if options.live && self.origin != "examples" {
            ensure!(
                project.sets.values().all(|s| s.binding.is_some()),
                "live mode requires --bindings or a repository with bindings for each policy set"
            );
            project.info["capabilities"]["live"] = json!(true);
            project.info["capabilities"]["delivery"] = json!(options.allow_delivery);
        } else {
            ensure!(
                !options.allow_delivery,
                "delivery requires a trusted project"
            );
        }
        Ok(project)
    }
}

pub fn read(path: &Path, required: bool) -> Result<Option<Vec<u8>>> {
    use std::io::Read;
    let meta = match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !required => return Ok(None),
        other => other.with_context(|| path.display().to_string())?,
    };
    const LIMIT: u64 = 8 << 20;
    ensure!(
        meta.is_file() && meta.len() <= LIMIT,
        "expected a regular file up to 8 MiB: {}",
        path.display()
    );
    let mut data = vec![];
    fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() <= LIMIT as usize, "file too large");
    Ok(Some(data))
}
