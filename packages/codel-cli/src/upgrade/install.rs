//! Keep package managers in control of their installations. Standalone updates
//! stage and verify the replacement on the same filesystem as the running CLI.
use super::{Release, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const SOURCE_GUIDANCE: &str = "Cargo cannot verify ownership of this build. From an updated Codel checkout run: cargo install --locked --path packages/codel-cli --root \"${CORINT_INSTALL_PREFIX:-$HOME/.corint}\" --force";
const REPOSITORY: &str = "https://github.com/corintai/Codel.git";
const FORMULA: &str = "corintai/tap/codel";
const INSTALLER: &str = include_str!("../../../../scripts/install.sh");

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Method {
    Standalone,
    Brew,
    Npm,
    Cargo,
    Source,
}

// A checkout's target directory and untracked binaries must never be installation targets.
// Check Cargo's record in the running binary's own root, including custom --root installs.
fn cargo_root(exe: &Path) -> Option<&Path> {
    if !exe.ends_with("bin/codel") {
        return None;
    }
    let root = exe.parent()?.parent()?;
    let bytes = fs::read(root.join(".crates2.json")).ok()?;
    let metadata: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let prefix = concat!("codel-cli ", env!("CARGO_PKG_VERSION"), " (");
    metadata["installs"]
        .as_object()?
        .iter()
        .any(|(id, record)| {
            id.starts_with(prefix)
                && record["bins"]
                    .as_array()
                    .is_some_and(|bins| bins.iter().any(|bin| bin == "codel"))
        })
        .then_some(root)
}

const STANDALONE: &str = ".codel-standalone.sha256";

// A shared prefix may contain Cargo metadata for unrelated executables.
// Leave unreadable, ambiguous or stale ownership of codel alone.
fn cargo_claims_binary(dir: &Path) -> bool {
    let file = dir.join("../.crates2.json");
    if !file.is_file() {
        return dir.join("../.crates.toml").is_file();
    }
    let Ok(bytes) = fs::read(file) else {
        return true;
    };
    let Ok(data) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return true;
    };
    data["installs"].as_object().is_none_or(|records| {
        records.values().any(|record| {
            record["bins"]
                .as_array()
                .is_none_or(|bins| bins.iter().any(|b| b == "codel"))
        })
    })
}

fn standalone_record(exe: &Path) -> bool {
    let path = exe.with_file_name(STANDALONE);
    if !path
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= 65)
    {
        return false;
    }
    fs::read_to_string(path)
        .is_ok_and(|expected| digest(exe).is_ok_and(|hash| hash == expected.trim()))
}

fn replace_standalone(staged: &Path, exe: &Path) -> Result<()> {
    use std::io::Write;
    let mut record = tempfile::NamedTempFile::new_in(exe.parent().unwrap())?;
    writeln!(record, "{}", digest(staged)?)?;
    record.persist(exe.with_file_name(STANDALONE))?;
    fs::rename(staged, exe)?;
    Ok(())
}

impl Method {
    pub fn detect(exe: &Path) -> Self {
        let dir = exe.parent().expect("executable directory");
        if exe.ancestors().any(|p| p.ends_with("Cellar/codel")) {
            return Self::Brew;
        }
        if exe.ancestors().any(|p| p.ends_with("node_modules")) {
            return Self::Npm;
        }
        if standalone_record(exe) {
            return Self::Standalone;
        }
        if cargo_root(exe).is_some() {
            return Self::Cargo;
        }
        let custom_cargo = env::var_os("CARGO_HOME").map(PathBuf::from);
        let custom_target = env::var_os("CARGO_TARGET_DIR").map(PathBuf::from);
        if dir.ends_with(".cargo/bin")
            || cargo_claims_binary(dir)
            || custom_cargo
                .is_some_and(|home| home.join("bin").canonicalize().is_ok_and(|p| p == dir))
            || exe
                .ancestors()
                .any(|p| p.ends_with("target") || custom_target.as_deref() == Some(p))
        {
            return Self::Source;
        }
        Self::Standalone
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Standalone => "standalone",
            Self::Brew => "homebrew",
            Self::Npm => "npm",
            Self::Cargo => "cargo",
            Self::Source => "source",
        }
    }

    pub fn restriction(self, pin: Option<&str>) -> Option<&'static str> {
        match self {
            Self::Source => Some(SOURCE_GUIDANCE),
            Self::Brew if pin.is_some() => Some("Homebrew only supports the latest formula. Use a standalone installation to select a version."),
            _ => None,
        }
    }

    pub fn install(
        self,
        exe: &Path,
        current: &Release,
        target: &Release,
        full: bool,
    ) -> Result<()> {
        match self {
            Self::Standalone => standalone(exe, current, target, full),
            Self::Brew => {
                let prefix = command_path("brew", &["--prefix", FORMULA])?;
                if prefix.join("bin/codel").canonicalize()? != exe {
                    return Err("brew on PATH manages a different Codel installation".into());
                }
                invoke(Command::new("brew").arg("update"))?;
                invoke(Command::new("brew").args(["upgrade", FORMULA]))?;
                let installed = command_path("brew", &["--prefix", FORMULA])?.join("bin/codel");
                verify(Command::new(installed), target)
            }
            Self::Npm => {
                let root = command_path("npm", &["root", "-g"])?.canonicalize()?;
                let package = root.join("@corint/codel-cli");
                let platform = exe.parent().unwrap();
                let scope = platform.parent().ok_or("invalid npm installation path")?;
                let owned =
                    scope == root.join("@corint") || scope == package.join("node_modules/@corint");
                if !owned
                    || !platform
                        .file_name()
                        .and_then(|s| s.to_str())
                        .is_some_and(|s| s.starts_with("codel-cli-"))
                    || !package.join("codel.cjs").is_file()
                {
                    return Err("this is not the active global npm installation. Update @corint/codel-cli in the project that owns it".into());
                }
                // Pin the version we actually showed, even if latest moves during confirmation.
                invoke(Command::new("npm").args([
                    "install",
                    "-g",
                    "--include=optional",
                    &format!("@corint/codel-cli@{}", target.version),
                ]))?;
                let mut launcher = Command::new("node");
                launcher.arg(package.join("codel.cjs"));
                verify(launcher, target)
            }
            Self::Cargo => {
                let root = cargo_root(exe).ok_or(SOURCE_GUIDANCE)?;
                // Build the selected tag independently of the caller's checkout and Cargo config.
                let work = tempfile::tempdir()?;
                invoke(
                    Command::new("cargo")
                        .current_dir(work.path())
                        .args([
                            "install",
                            "--locked",
                            "--force",
                            "--git",
                            REPOSITORY,
                            "--tag",
                            &format!("v{}", target.version),
                            "--version",
                            &format!("={}", target.version),
                            "--bin",
                            "codel",
                            "--root",
                        ])
                        .arg(root)
                        .args(if full {
                            &["--features", "all-connectors"][..]
                        } else {
                            &[]
                        })
                        .arg("codel-cli"),
                )?;
                verify(Command::new(exe), target)?;
                verify_edition(exe, if full { "full" } else { "standard" })
            }
            Self::Source => Err(SOURCE_GUIDANCE.into()),
        }
    }
}

fn invoke(cmd: &mut Command) -> Result<Vec<u8>> {
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run {}: {e}", cmd.get_program().to_string_lossy()))?;
    if !out.status.success() {
        return Err(format!(
            "{} failed ({}): {}",
            cmd.get_program().to_string_lossy(),
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        )
        .into());
    }
    Ok(out.stdout)
}

fn command_path(program: &str, args: &[&str]) -> Result<PathBuf> {
    let output = invoke(Command::new(program).args(args))?;
    let path = PathBuf::from(std::str::from_utf8(&output)?.trim());
    if !path.is_absolute() {
        return Err(format!("invalid {program} installation path").into());
    }
    Ok(path)
}

fn verify(mut cmd: Command, target: &Release) -> Result<()> {
    let bytes = invoke(cmd.args(["version", "--json"]))?;
    if !Release::parse(&bytes)?.same(target) {
        return Err("installed CLI version or build differs from the selected release".into());
    }
    Ok(())
}

pub(super) fn verify_current(exe: &Path, current: &Release) -> Result<()> {
    verify(Command::new(exe), current)?;
    verify_edition(exe, "standard")
}

fn verify_edition(exe: &Path, edition: &str) -> Result<()> {
    let bytes = invoke(Command::new(exe).arg("capabilities"))?;
    let info: serde_json::Value = serde_json::from_slice(&bytes)?;
    let empty = if edition == "full" {
        "disabled"
    } else {
        "enabled"
    };
    if info["edition"] != edition || info["connectors"][empty] != serde_json::json!([]) {
        return Err("CLI connector set differs from the requested edition".into());
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
pub(super) struct Backup {
    pub release: Release,
    sha256: String,
}

fn backup_dir(exe: &Path) -> PathBuf {
    exe.with_file_name(format!(
        ".{}.rollback",
        exe.file_name().unwrap().to_string_lossy()
    ))
}

fn digest(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut fs::File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

pub(super) fn backup(exe: &Path, method: Method) -> Result<Backup> {
    if method != Method::Standalone {
        return Err("rollback is only available for standalone installations".into());
    }
    let dir = backup_dir(exe);
    if dir.is_symlink() || !dir.is_dir() {
        return Err("no standalone backup available".into());
    }
    let info: Backup = serde_json::from_slice(&fs::read(dir.join("backup.json"))?)?;
    info.release.validate()?;
    let binary = dir.join("codel");
    if !binary.symlink_metadata()?.is_file() || digest(&binary)? != info.sha256 {
        return Err("backup checksum mismatch".into());
    }
    Ok(info)
}

pub(super) fn lock(exe: &Path) -> Result<fs::File> {
    let file = fs::File::open(exe)?;
    file.try_lock()
        .map_err(|_| "another Codel upgrade is running")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if file.metadata()?.ino() != fs::metadata(exe)?.ino() {
            return Err("installation changed during upgrade, run the command again".into());
        }
    }
    Ok(file)
}

fn stage(exe: &Path, current: &Release, target: &Release, full: bool) -> Result<tempfile::TempDir> {
    let work = tempfile::Builder::new()
        .prefix(".codel-upgrade-")
        .tempdir_in(exe.parent().unwrap())?;
    // Execute the installer embedded at build time, never a remote shell script.
    invoke(
        Command::new("bash")
            .args([
                "--noprofile",
                "--norc",
                "-c",
                INSTALLER,
                "codel-install",
                "--version",
                &target.version,
            ])
            .args(full.then_some("--full"))
            .env(
                "CODEL_EXPECT_FULL_SHA256",
                if current.same(target) && full {
                    option_env!("CODEL_FULL_ARCHIVE_SHA256").unwrap_or("")
                } else {
                    ""
                },
            )
            .env_remove("BASH_ENV")
            .env_remove("CORINT_INSTALL_PREFIX")
            .env("CODEL_INSTALL_DIR", work.path()),
    )?;
    let staged = work.path().join("codel");
    verify(Command::new(&staged), target)?;
    verify_edition(&staged, if full { "full" } else { "standard" })?;

    Ok(work)
}

pub(super) fn playground(
    dest: &Path,
    current: &Release,
    target: &Release,
    in_place: bool,
    check: impl Fn(&Path) -> anyhow::Result<()>,
) -> Result<()> {
    let dir = dest.parent().unwrap();
    let _lock = if !in_place {
        fs::create_dir_all(dir)?;
        let file = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(".playground-upgrade.lock"))?;
        file.try_lock()
            .map_err(|_| "another Full installation is running")?;
        if let Ok(meta) = dest.symlink_metadata() {
            if !meta.is_file() || !standalone_record(dest) || cargo_claims_binary(dir) {
                return Err("Full destination already contains an unmanaged executable".into());
            }
            if verify(Command::new(dest), target).is_ok() && verify_edition(dest, "full").is_ok() {
                check(dest)?;
                return Ok(());
            }
        }
        Some(file)
    } else {
        None
    };
    let mut work = stage(dest, current, target, true)?;
    if let Err(error) = check(&work.path().join("codel")) {
        if target.same(current) {
            return Err(error.into());
        }
        // A changed example snapshot cannot accept the pending request or history.
        // Only a handoff incompatibility permits falling back, never a failed checksum.
        eprintln!(
            "Playground: Full {} cannot resume this session. Trying {}.",
            target.version, current.version
        );
        work = stage(dest, current, current, true)?;
        check(&work.path().join("codel"))?;
    }
    if in_place {
        commit(dest, current, &work)
    } else {
        replace_standalone(&work.path().join("codel"), dest)
    }
}

fn standalone(exe: &Path, current: &Release, target: &Release, full: bool) -> Result<()> {
    let work = stage(exe, current, target, full)?;
    commit(exe, current, &work)
}

fn commit(exe: &Path, current: &Release, work: &tempfile::TempDir) -> Result<()> {
    let staged = work.path().join("codel");
    let dir = backup_dir(exe);
    let old = work.path().join("previous");
    fs::copy(exe, &old)?;
    let info = serde_json::json!({"release":current,"sha256":digest(&old)?});
    let manifest = work.path().join("backup.json");
    fs::write(&manifest, serde_json::to_vec(&info)?)?;
    if dir.try_exists()? {
        if dir.is_symlink() || !dir.join("backup.json").is_file() {
            return Err(format!("unexpected backup directory: {}", dir.display()).into());
        }
    } else {
        fs::create_dir(&dir)?;
    }
    fs::rename(old, dir.join("codel"))?;
    fs::rename(manifest, dir.join("backup.json"))?;
    replace_standalone(&staged, exe)
}

pub(super) fn restore(exe: &Path, target: &Release) -> Result<()> {
    if !backup(exe, Method::Standalone)?.release.same(target) {
        return Err("backup changed during confirmation".into());
    }
    let dir = backup_dir(exe);
    replace_standalone(&dir.join("codel"), exe)?;
    let _ = fs::remove_file(dir.join("backup.json"));
    let _ = fs::remove_dir(dir);
    Ok(())
}
