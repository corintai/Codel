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
    .arg(format!("{RELEASES}/{path}/version.json"))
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

pub fn run(options: &Options) -> Result<()> {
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
    } else {
        fetch(pin)?
    };
    let newer = target.build > current.build;
    let platform = format!("{}-{}", env::consts::OS, env::consts::ARCH);
    let change = options.rollback || newer || (pin.is_some() && !target.same(&current));
    if !options.json {
        if change {
            println!(
                "Codel CLI {} → {} ({})",
                current.version,
                target.version,
                method.name()
            );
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
    let restriction = method.restriction(pin);
    let status = if options.check {
        if newer {
            "update_available"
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
            } else if !newer {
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
            method.install(&exe, &current, &target)?;
            "installed"
        }
    };
    if options.json {
        println!(
            "{}",
            json!({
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
                    "Release available. Run codel upgrade{} to install.",
                    pin.map(|v| format!(" --version {v}")).unwrap_or_default()
                ),
            },
        }
    }
    Ok(())
}
