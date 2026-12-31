//! Release selection and the interactive CLI. Only explicit upgrades may install code.
mod install;
mod notice;

use chrono::NaiveDateTime;
use clap::Args;
pub(super) use notice::notify;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    env,
    io::{self, IsTerminal, Write},
    process::{Command, Stdio},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const RELEASES: &str = "https://github.com/corintai/Codel/releases";

#[derive(Args)]
pub struct Options {
    /// Report the available release without installing it.
    #[arg(long, conflicts_with_all = ["rollback","yes"])]
    check: bool,
    /// Select a specific stable release (X.Y.Z or vX.Y.Z).
    #[arg(long, value_name = "X.Y.Z", value_parser = version, conflicts_with = "rollback")]
    version: Option<String>,
    /// Switch to the Full CLI with all connectors at this version.
    #[arg(long, conflicts_with_all = ["standard","rollback"])]
    full: bool,
    /// Switch to the Standard CLI with built-in connectors at this version.
    #[arg(long, conflicts_with = "rollback")]
    standard: bool,
    /// Restore the last standalone backup without contacting GitHub.
    #[arg(long)]
    rollback: bool,
    /// Show the full release notes for the selected version.
    #[arg(long)]
    changelog: bool,
    /// Confirm installation or rollback without prompting.
    #[arg(short, long)]
    yes: bool,
    /// Emit JSON without prompting. Use --yes to authorize changes.
    #[arg(long)]
    pub json: bool,
}

fn version(input: &str) -> std::result::Result<String, String> {
    let v = input.strip_prefix('v').unwrap_or(input);
    if v.split('.').count() != 3
        || v.split('.').any(|part| {
            part.is_empty()
                || (part.len() > 1 && part.starts_with('0'))
                || !part.bytes().all(|b| b.is_ascii_digit())
                || part.parse::<u64>().is_err()
        })
    {
        return Err("expected a stable version X.Y.Z".into());
    }
    Ok(v.to_owned())
}

#[derive(Deserialize, Serialize)]
struct Release {
    version: String,
    build: u64,
    changelog: Vec<String>,
}

impl Release {
    fn parse(bytes: &[u8]) -> Result<Self> {
        let release: Self = serde_json::from_slice(bytes)?;
        release.validate()?;
        Ok(release)
    }

    fn validate(&self) -> Result<()> {
        let build = self.build.to_string();
        if !version(&self.version).is_ok_and(|v| v == self.version)
            || build.len() != 12
            || NaiveDateTime::parse_from_str(&build, "%Y%m%d%H%M").is_err()
        {
            return Err("invalid release metadata".into());
        }
        Ok(())
    }

    fn current() -> Self {
        Self::parse(codel::VERSION_JSON.as_bytes()).expect("embedded version.json")
    }

    fn same(&self, other: &Self) -> bool {
        self.build == other.build && self.version == other.version
    }
}

fn metadata_request(pin: Option<&str>) -> Command {
    let path = pin.map_or_else(|| "latest/download".into(), |v| format!("download/v{v}"));
    https_request(&format!("{RELEASES}/{path}/version.json"))
}

fn https_request(url: &str) -> Command {
    let mut cmd = Command::new("curl");
    cmd.args([
        "-q",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "-fsSL",
        "--connect-timeout",
        "5",
        "--max-time",
        "15",
        "--max-filesize",
        "1048576",
    ])
    .arg(url)
    .stdin(Stdio::null());
    cmd
}

fn fetch(pin: Option<&str>) -> Result<Release> {
    let out = metadata_request(pin)
        .output()
        .map_err(|e| format!("cannot run curl: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "cannot fetch GitHub release metadata: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )
        .into());
    }
    let release = Release::parse(&out.stdout)?;
    if pin.is_some_and(|v| v != release.version) {
        return Err("version.json does not match the requested release".into());
    }
    Ok(release)
}

fn confirm(options: &Options) -> Result<bool> {
    if options.yes {
        return Ok(true);
    }
    if options.json || !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err("confirmation required, pass --yes to proceed or --check to inspect".into());
    }
    print!("Continue? [y/N] ");
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    Ok(matches!(
        line.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

// Older standalone upgraders compare the staged binary's --version with
// "codel-cli X.Y.Z" verbatim. Only their temporary probe needs the old format.
pub(crate) fn legacy_version_probe() -> bool {
    let Some(dir) = env::var_os("CODEL_INSTALL_DIR").map(std::path::PathBuf::from) else {
        return false;
    };
    dir.file_name()
        .is_some_and(|name| name.as_encoded_bytes().starts_with(b".codel-upgrade-"))
        && env::current_exe().is_ok_and(|exe| {
            exe.parent().is_some_and(|work| {
                work.parent() == Some(dir.as_path())
                    && work
                        .file_name()
                        .is_some_and(|name| name.as_encoded_bytes().starts_with(b".codel."))
            })
        })
}

pub(crate) fn edition() -> &'static str {
    let info = codel::capabilities();
    let connectors = &info["connectors"];
    if connectors["enabled"] == json!([]) {
        "standard"
    } else if connectors["disabled"] == json!([]) {
        "full"
    } else {
        "custom"
    }
}

const CUSTOM: &str =
    "Custom connector build. Rebuild with your --connectors selection to upgrade, or use --check.";
const MANAGED: &str = "This package manager distributes Standard only. Install the standalone CLI with scripts/install.sh --full in a separate prefix.";

fn playground_path(exe: &std::path::Path, method: install::Method) -> Option<std::path::PathBuf> {
    if method == install::Method::Standalone {
        return Some(exe.to_owned());
    }
    // Never replace a checkout artifact or a package manager's binary.
    let home = std::path::PathBuf::from(env::var_os("HOME")?);
    home.is_absolute()
        .then(|| home.join(".codel-full/bin/codel"))
}

pub(crate) fn playground_offer() -> Option<serde_json::Value> {
    let exe = env::current_exe().ok()?.canonicalize().ok()?;
    let method = install::Method::detect(&exe);
    let edition = edition();
    if edition == "full" {
        return None;
    }
    let path = playground_path(&exe, method);
    let available = edition == "standard" && path.is_some();
    Some(json!({
        "method":method.name(), "edition":edition, "available":available,
        "path":if available { path } else { Some(exe) },
        "bytes":option_env!("CODEL_FULL_ARCHIVE_BYTES").and_then(|n| n.parse::<u64>().ok())
    }))
}

// GitHub's "latest" marker can lag behind a GitHub-only CLI release.
fn newest_full(releases: &serde_json::Value, platform: &str) -> Option<String> {
    releases
        .as_array()?
        .iter()
        .filter_map(|release| {
            if release["draft"] != false || release["prerelease"] != false {
                return None;
            }
            let tag = release["tag_name"].as_str()?.strip_prefix('v')?;
            let v = version(tag).ok()?;
            if tag != v {
                return None;
            }
            let archive = format!("codel-cli-{v}-{platform}-full.tar.gz");
            let assets = release["assets"].as_array()?;
            ["version.json", "SHA256SUMS", &archive]
                .iter()
                .all(|name| assets.iter().any(|a| a["name"] == *name))
                .then_some(v)
        })
        .max_by_key(|v| version_order(v))
}

// Both release metadata and tags pass through version() before comparison.
fn version_order(v: &str) -> Vec<u64> {
    v.split('.').filter_map(|part| part.parse().ok()).collect()
}

fn playground_release(current: &Release) -> Result<Release> {
    let platform = format!(
        "{}-{}",
        if cfg!(target_os = "macos") {
            "darwin"
        } else {
            env::consts::OS
        },
        if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x64"
        }
    );
    let response =
        https_request("https://api.github.com/repos/corintai/Codel/releases?per_page=10")
            .output()?;
    let newest = response
        .status
        .success()
        .then(|| serde_json::from_slice(&response.stdout).ok())
        .flatten()
        .and_then(|releases| newest_full(&releases, &platform));
    match newest {
        Some(v) if version_order(&v) > version_order(&current.version) => fetch(Some(&v)),
        Some(_) => Ok(Release::current()),
        None => {
            // API rate limits must not disable the regular release download.
            Ok(fetch(None)
                .ok()
                .filter(|r| version_order(&r.version) > version_order(&current.version))
                .unwrap_or_else(Release::current))
        }
    }
}

// The browser confirms the running build. Only the server chooses a URL, version and path.
pub(crate) fn playground_full(
    check: impl Fn(&std::path::Path) -> anyhow::Result<()>,
) -> Result<std::path::PathBuf> {
    let exe = env::current_exe()?.canonicalize()?;
    let method = install::Method::detect(&exe);
    if edition() != "standard" {
        return Err("Only Standard can switch to Full.".into());
    }
    let dest = playground_path(&exe, method).ok_or("Missing installation directory")?;
    let _guard = install::lock(&exe)?;
    let current = Release::current();
    install::verify_current(&exe, &current)?;
    let target = playground_release(&current)?;
    install::playground(
        &dest,
        &current,
        &target,
        method == install::Method::Standalone,
        check,
    )?;
    Ok(dest)
}

pub fn run(options: &Options) -> Result<()> {
    let edition = edition();
    if !options.check && edition == "custom" {
        return Err(CUSTOM.into());
    }
    let selecting = options.full || options.standard;
    let full = options.full || (!options.standard && edition == "full");
    let requested = if full { "full" } else { "standard" };
    let exe = env::current_exe()?.canonicalize()?;
    let method = install::Method::detect(&exe);
    let current = Release::current();
    let pin = options.version.as_deref();
    // Lock the original executable before waiting for the network or confirmation.
    let _guard = if matches!(method, install::Method::Standalone | install::Method::Cargo)
        && !options.check
    {
        Some(install::lock(&exe)?)
    } else {
        None
    };
    let target = if options.rollback {
        install::backup(&exe, method)?.release
    } else if selecting && pin.is_none() {
        Release::current()
    } else {
        fetch(pin)?
    };
    let newer = target.build > current.build;
    let platform = format!("{}-{}", env::consts::OS, env::consts::ARCH);
    let change = options.rollback
        || (selecting && requested != edition)
        || newer
        || (pin.is_some() && !target.same(&current));
    if !options.json {
        if change {
            if selecting {
                println!(
                    "Codel CLI {} {edition} → {} {requested} ({})",
                    current.version,
                    target.version,
                    method.name()
                );
            } else {
                println!(
                    "Codel CLI {} → {} ({})",
                    current.version,
                    target.version,
                    method.name()
                );
            }
        }
        if options.changelog {
            for line in &target.changelog {
                println!(
                    "{}",
                    line.chars().filter(|c| !c.is_control()).collect::<String>()
                );
            }
        }
    }
    let restriction = if edition == "custom" {
        Some(CUSTOM)
    } else if full && matches!(method, install::Method::Npm | install::Method::Brew) {
        Some(MANAGED)
    } else {
        method.restriction(pin)
    };
    let status = if options.check {
        if newer {
            "update_available"
        } else if change && current.same(&target) {
            "different_edition"
        } else if change {
            "different_version"
        } else {
            "up_to_date"
        }
    } else if !change {
        "up_to_date"
    } else {
        if let Some(message) = restriction {
            return Err(message.into());
        }
        if !options.json && !options.yes {
            if options.rollback {
                println!("Restore the previous executable and consume its backup.");
            } else if !newer && !current.same(&target) {
                println!("The requested build predates the installed build.");
            }
        }
        if !confirm(options)? {
            "cancelled"
        } else if options.rollback {
            install::restore(&exe, &target)?;
            "rolled_back"
        } else {
            if method == install::Method::Cargo && !options.json {
                println!(
                    "Building Codel CLI from tag v{} with Cargo…",
                    target.version
                );
            }
            method.install(&exe, &current, &target, full)?;
            "installed"
        }
    };
    if options.json {
        println!(
            "{}",
            json!({
                "edition":edition, "requested_edition":if options.rollback {None} else {Some(requested)},
                "status":status, "install_method":method.name(), "path":exe, "platform":platform,
                "current":{"version":current.version,"build":current.build},
                "target":target, "update_available":newer, "restriction":restriction
            })
        );
    } else {
        match status {
            "cancelled" => println!("Cancelled."),
            "up_to_date" => println!(
                "Codel CLI {} ({}) is up to date.",
                current.version,
                method.name()
            ),
            "installed" => println!("Installed Codel CLI {}.", target.version),
            "rolled_back" => println!("Restored Codel CLI {}.", target.version),
            _ => match restriction {
                Some(message) => println!("{message}"),
                None => println!(
                    "Release available. Run codel upgrade{}{} to install.",
                    if options.full {
                        " --full"
                    } else if options.standard {
                        " --standard"
                    } else {
                        ""
                    },
                    pin.map(|v| format!(" --version {v}")).unwrap_or_default()
                ),
            },
        }
    }
    Ok(())
}

#[cfg(test)]
mod playground_tests {
    use super::*;

    #[test]
    fn newest_stable_full_matches_platform_and_required_assets() {
        let release = |v: &str, platform: &str| {
            json!({
                "tag_name":format!("v{v}"), "draft":false, "prerelease":false,
                "assets":[{"name":"version.json"},{"name":"SHA256SUMS"},
                    {"name":format!("codel-cli-{v}-{platform}-full.tar.gz")}]
            })
        };
        let mut pre = release("0.2.0", "linux-x64");
        pre["prerelease"] = json!(true);
        let mut incomplete = release("0.1.11", "linux-x64");
        incomplete["assets"][1]["name"] = json!("missing");
        let list = json!([
            release("0.1.9", "linux-x64"),
            release("0.1.10", "linux-x64"),
            release("0.2.0", "darwin-arm64"),
            pre,
            incomplete
        ]);
        assert_eq!(newest_full(&list, "linux-x64").as_deref(), Some("0.1.10"));
        assert_eq!(newest_full(&list, "linux-arm64"), None);
    }
}
