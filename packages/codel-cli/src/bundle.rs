use clap::Args;
use sha2::{Digest, Sha256};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

type Files = &'static [(&'static str, &'static str)];
const SPEC: Files = codel::spec::FILES;
const TOOLKIT: Files = include!(concat!(env!("OUT_DIR"), "/files.rs"));
const SKILL_DIR: &str = "skills/codel-toolkit";

#[derive(Args)]
#[group(multiple = false)]
pub struct Spec {
    /// Language topic, "rules" with a rule ID or "errors" with a diagnostic code.
    #[arg(num_args=1..=2)]
    topic: Vec<String>,
    /// Print the absolute directory containing README.md and versions.json.
    #[arg(long)]
    path: bool,
    /// Copy the complete specification into a new or empty directory.
    #[arg(long, value_name = "DIR")]
    export: Option<PathBuf>,
}

#[derive(Args)]
#[group(multiple = false)]
pub struct Skill {
    /// Print the absolute directory containing SKILL.md.
    #[arg(long)]
    path: bool,
    /// Copy the toolkit into a new or empty directory.
    #[arg(long, value_name = "DIR")]
    export: Option<PathBuf>,
    /// Create DIR/codel-toolkit in an agent's skills directory without replacing it.
    #[cfg(unix)]
    #[arg(long, value_name = "DIR")]
    link: Option<PathBuf>,
}

pub fn spec(options: &Spec) -> io::Result<()> {
    if let Some(topic) = options.topic.first() {
        let manifest: serde_json::Value =
            serde_json::from_str(codel::spec::get("versions.json").unwrap())?;
        let version = manifest["latest_supported"]
            .as_str()
            .ok_or_else(|| io::Error::other("no released spec"))?;
        let doc = codel::spec::get(&format!("{version}/{topic}.md"))
            .ok_or_else(|| io::Error::other("unknown topic"))?;
        if let Some(code) = options.topic.get(1) {
            let row = doc
                .lines()
                .find(|l| {
                    matches!(topic.as_str(), "errors" | "rules") && l.contains(&format!("`{code}`"))
                })
                .ok_or_else(|| io::Error::other("unknown diagnostic"))?;
            println!("{row}");
        } else {
            print!("{doc}");
        }
    } else if let Some(dir) = &options.export {
        export(dir, SPEC)?;
    } else if options.path {
        println!("{}", bundle()?.join("spec").display());
    } else {
        print!("{}", codel::spec::get("README.md").expect("bundled index"));
    }
    Ok(())
}

pub fn skill(options: &Skill) -> io::Result<()> {
    #[cfg(unix)]
    if let Some(dir) = &options.link {
        let target = bundle()?.join(SKILL_DIR);
        fs::create_dir_all(dir)?;
        let link = dir.join("codel-toolkit");
        if fs::read_link(&link).ok().as_ref() != Some(&target) {
            std::os::unix::fs::symlink(target, &link).map_err(|e| {
                io::Error::new(e.kind(), format!("cannot link {}: {e}", link.display()))
            })?;
        }
        println!("{}", link.display());
        return Ok(());
    }
    if let Some(dir) = &options.export {
        export(dir, TOOLKIT)?;
    } else if options.path {
        println!("{}", bundle()?.join(SKILL_DIR).display());
    } else {
        print!(
            "{}",
            TOOLKIT
                .iter()
                .find(|(name, _)| *name == "SKILL.md")
                .expect("bundled skill")
                .1
        );
    }
    Ok(())
}

fn export(dir: &Path, files: Files) -> io::Result<()> {
    if dir.symlink_metadata().is_ok()
        && (dir.is_symlink() || !dir.is_dir() || fs::read_dir(dir)?.next().is_some())
    {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("expected a new or empty directory: {}", dir.display()),
        ));
    }
    write_files(dir, files)?;
    println!("{}", dir.canonicalize()?.display());
    Ok(())
}

fn write_files(dir: &Path, files: Files) -> io::Result<()> {
    use io::Write;
    for (name, text) in files {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::File::create_new(path)?.write_all(text.as_bytes())?;
    }
    Ok(())
}

// Keep links valid across binary upgrades. Different builds never rewrite a
// previous bundle, even if the product version has not changed.
fn bundle() -> io::Result<PathBuf> {
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("set HOME or use --export DIR"))?;
    let dir = home.join(".corint/codel");
    let base = dir.join(".bundles");
    let mut hash = Sha256::new();
    for (name, text) in SPEC.iter().chain(TOOLKIT) {
        hash.update(name);
        hash.update([0]);
        hash.update(text);
        hash.update([0]);
    }
    let id = format!("{:x}", hash.finalize());
    let root = base.join(format!("{}-{}", env!("CARGO_PKG_VERSION"), &id[..16]));
    if !root.try_exists()? {
        fs::create_dir_all(&base)?;
        let staging = tempfile::tempdir_in(&base)?;
        write_files(&staging.path().join("spec"), SPEC)?;
        write_files(&staging.path().join(SKILL_DIR), TOOLKIT)?;
        // A concurrent invocation may have finished the same bundle first.
        if let Err(e) = fs::rename(staging.path(), &root) {
            if !root.is_dir() {
                return Err(e);
            }
        }
    }
    for (dir, files) in [("spec", SPEC), (SKILL_DIR, TOOLKIT)] {
        for (name, text) in files {
            let file = root.join(dir).join(name);
            if fs::read(&file)? != text.as_bytes() {
                return Err(io::Error::other(format!(
                    "modified bundle file: {}",
                    file.display()
                )));
            }
        }
    }
    #[cfg(unix)]
    {
        activate(&dir, root.strip_prefix(&dir).unwrap())?;
        Ok(dir)
    }
    #[cfg(not(unix))]
    Ok(root)
}

// Both public paths follow a single pointer, so even concurrent CLI versions
// switch the toolkit and its matching specification together.
#[cfg(unix)]
fn activate(dir: &Path, target: &Path) -> io::Result<()> {
    use std::os::unix::fs::symlink;
    let skills = dir.join("skills");
    if skills.is_symlink() {
        return Err(io::Error::other(format!(
            "refusing to write through {}",
            skills.display()
        )));
    }
    fs::create_dir_all(&skills)?;
    let current = dir.join(".current");
    let spec = dir.join("spec");
    let skill = dir.join(SKILL_DIR);
    let links = [
        (&skill, Path::new("../.current/skills/codel-toolkit")),
        (&spec, Path::new(".current/spec")),
        (&current, target),
    ];
    let mut changes = Vec::new();
    for (path, next) in links {
        match fs::read_link(path) {
            Ok(old) if old == next => continue,
            Ok(old) if path == &current && managed_bundle(&old) => {}
            // Migrate the direct link created before the toolkit had a stable path.
            Ok(old)
                if path == &spec
                    && old.ends_with("spec")
                    && old.parent().is_some_and(managed_bundle) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                changes.push((path, next, false));
                continue;
            }
            _ => {
                return Err(io::Error::other(format!(
                    "refusing to replace {}; use --export DIR for a separate copy",
                    path.display()
                )))
            }
        }
        changes.push((path, next, true));
    }
    for (path, next, replace) in changes {
        if replace {
            let staging = tempfile::tempdir_in(dir)?;
            let link = staging.path().join("link");
            symlink(next, &link)?;
            fs::rename(link, path)?;
        } else if let Err(e) = symlink(next, path) {
            if fs::read_link(path).as_deref().ok() != Some(next) {
                return Err(e);
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn managed_bundle(target: &Path) -> bool {
    let Some(id) = target.to_str().and_then(|s| s.strip_prefix(".bundles/")) else {
        return false;
    };
    id.rsplit_once('-').is_some_and(|(version, hash)| {
        !version.is_empty()
            && !version.contains('/')
            && hash.len() == 16
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
    })
}
