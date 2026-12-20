use super::{metadata_request, Release};
use std::{
    env, fs,
    io::{self, IsTerminal},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Only human-readable help and version output may display a cached hint.
/// Network access runs out of process with all terminal streams detached.
fn notify_inner() -> io::Result<()> {
    let Some(root) = env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            env::var_os("HOME")
                .map(|p| PathBuf::from(p).join(".cache"))
                .filter(|p| p.is_absolute())
        })
    else {
        return Ok(());
    };
    if let Some(latest) = cached(&root.join("codel"), metadata_request(None))? {
        let current = Release::current();
        if latest.build > current.build {
            eprintln!(
                "Codel CLI {} is available (installed {}). Run 'codel upgrade' to update.",
                latest.version, current.version
            );
        }
    }
    Ok(())
}

fn cached(dir: &Path, request: Command) -> io::Result<Option<Release>> {
    fs::create_dir_all(dir)?;
    let guard = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("check.lock"))?;
    cached_with_guard(dir, request, guard)
}

fn cached_with_guard(dir: &Path, request: Command, guard: fs::File) -> io::Result<Option<Release>> {
    match guard.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => return Ok(None),
        Err(fs::TryLockError::Error(error)) => return Err(error),
    }
    let result = read_or_refresh(dir, request);
    // A concurrent fork can retain a duplicate until exec. Closing just
    // this descriptor would keep later checks locked out in the meantime.
    guard.unlock()?;
    result
}

fn read_or_refresh(dir: &Path, mut request: Command) -> io::Result<Option<Release>> {
    let cache = dir.join("latest.json");
    if let Ok(meta) = cache.symlink_metadata() {
        if !meta.is_file() {
            return Ok(None);
        }
        if meta.modified()?.elapsed().is_ok_and(|age| age < DAY) {
            if meta.len() > 1048576 {
                return Ok(None);
            }
            return Ok(Release::parse(&fs::read(cache)?).ok());
        }
    }
    // Reserve this day's attempt even on network failure. An empty or partial
    // response is ignored on the next invocation.
    let file = tempfile::NamedTempFile::new_in(dir)?.persist(cache)?;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        request.process_group(0);
    }
    request.stdout(file).stderr(Stdio::null()).spawn()?;
    Ok(None)
}

fn opted_in(enabled: Option<&str>, disabled: Option<&str>) -> bool {
    enabled == Some("1") && disabled != Some("1")
}

pub(crate) fn notify() {
    if opted_in(
        env::var("CODEL_UPDATE_CHECK").ok().as_deref(),
        env::var("CODEL_NO_UPDATE_CHECK").ok().as_deref(),
    ) && io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && io::stderr().is_terminal()
        && env::var_os("CI").is_none()
    {
        let _ = notify_inner();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_checks_require_explicit_opt_in() {
        assert!(!opted_in(None, None));
        assert!(!opted_in(None, Some("0")));
        assert!(!opted_in(Some("0"), None));
        assert!(!opted_in(Some("true"), None));
        assert!(opted_in(Some("1"), None));
        assert!(!opted_in(Some("1"), Some("1")));
    }

    #[cfg(unix)]
    #[test]
    fn duplicate_descriptor_does_not_extend_cache_lock_on_failure_or_hit() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let missing = || Command::new(dir.join("missing-curl"));
        let open = || {
            fs::File::options()
                .create(true)
                .truncate(false)
                .write(true)
                .open(dir.join("check.lock"))
                .unwrap()
        };
        let guard = open();
        let inherited = guard.try_clone().unwrap();
        assert!(cached_with_guard(dir, missing(), guard).is_err());
        let guard = open();
        let second = guard.try_clone().unwrap();
        fs::write(dir.join("latest.json"), codel::VERSION_JSON).unwrap();
        assert!(cached_with_guard(dir, missing(), guard).unwrap().is_some());
        let exclusive = open();
        exclusive.try_lock().unwrap();
        assert!(cached(dir, missing()).unwrap().is_none());
        drop((inherited, second));
    }

    #[test]
    fn cache_limits_attempts_even_after_failure() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let file = dir.join("latest.json");
        let missing = || Command::new(dir.join("missing-curl"));
        // A missing command simulates an offline check. No second attempt today.
        assert!(cached(dir, missing()).is_err());
        assert!(cached(dir, missing()).unwrap().is_none());
        fs::write(&file, codel::VERSION_JSON).unwrap();
        assert!(cached(dir, missing())
            .unwrap()
            .unwrap()
            .same(&Release::current()));
        fs::File::open(file)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - DAY)
            .unwrap();
        assert!(cached(dir, missing()).is_err());
    }
}
