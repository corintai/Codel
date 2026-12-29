//! Read immutable file snapshots after the host approves the original URI.
//! Never include credentials, object names or client errors in diagnostics.
use super::{err, invalid, resolve_config_value, Error, Result};
use std::{
    io::Write,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

const MAX_BYTES: usize = 256 * 1024 * 1024;

pub enum Location {
    Local(PathBuf),
    Https(reqwest::Url),
    #[cfg(feature = "opendal")]
    Storage {
        operator: opendal::Operator,
        key: String,
    },
}

fn unavailable() -> Error {
    err(
        "E_BINDING",
        "file snapshot unavailable or exceeds the size limit",
    )
}

/// Identify the backend before opening an operator or downloading a snapshot.
pub fn check_connector(path: &Path) -> Result<()> {
    let input = resolve_config_value(path.to_str().ok_or_else(invalid)?)?;
    check_scheme(&input)
}

fn check_scheme(input: &str) -> Result<()> {
    match input.split_once("://").map(|(scheme, _)| scheme) {
        Some("gs") => super::require("file-gcs"),
        Some(scheme @ ("s3" | "oss" | "hdfs" | "sftp")) => {
            super::require(&format!("file-{scheme}"))
        }
        _ => Ok(()),
    }
}

impl Location {
    pub fn resolve(base: &Path, path: &Path) -> Result<Self> {
        let input = resolve_config_value(path.to_str().ok_or_else(invalid)?)?;
        check_scheme(&input)?;
        if input.is_empty() || input.chars().any(char::is_control) {
            return Err(invalid());
        }
        let Some((scheme, address)) = input.split_once("://") else {
            return Ok(Self::Local(base.join(input)));
        };
        let lower = address.to_ascii_lowercase();
        if address.contains(['\\', '?', '#'])
            || lower.contains("%2f")
            || lower.contains("%5c")
            || lower
                .replace("%2e", ".")
                .split('/')
                .any(|part| matches!(part, "." | ".."))
        {
            return Err(invalid());
        }
        let url = reqwest::Url::parse(&input).map_err(|_| invalid())?;
        if url.password().is_some() || !url.username().is_empty() {
            return Err(invalid());
        }
        match scheme {
            "file" if address.starts_with('/') && !address.starts_with("//") => {
                url.to_file_path().map(Self::Local).map_err(|_| invalid())
            }
            "https" if url.host().is_some() => Ok(Self::Https(url)),
            "s3" | "gs" | "oss" | "hdfs" | "sftp" => {
                let (host, key) = address.split_once('/').ok_or_else(invalid)?;
                if host.is_empty()
                    || !host
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                    || key.is_empty()
                    || key.ends_with('/')
                    || key.split('/').any(str::is_empty)
                    || key.contains('%')
                {
                    return Err(invalid());
                }
                #[cfg(feature = "opendal")]
                {
                    let operator = storage::open(scheme, host)?;
                    Ok(Self::Storage {
                        operator,
                        key: key.to_owned(),
                    })
                }
                #[cfg(not(feature = "opendal"))]
                Err(disabled())
            }
            _ => Err(invalid()),
        }
    }

    /// Lists need bytes in memory, models need a private file for worker restarts.
    pub async fn read(&self) -> Result<Vec<u8>> {
        if let Self::Local(path) = self {
            return std::fs::read(path).map_err(|_| unavailable());
        }
        let mut bytes = Vec::new();
        self.download(&mut bytes).await?;
        Ok(bytes)
    }

    pub async fn snapshot(&self) -> Result<NamedTempFile> {
        let mut file = NamedTempFile::new().map_err(|_| unavailable())?;
        self.download(&mut file).await?;
        Ok(file)
    }

    async fn download(&self, output: &mut (impl Write + Send)) -> Result<()> {
        let mut remaining = MAX_BYTES;
        let mut append = |chunk: &[u8]| {
            remaining = remaining.checked_sub(chunk.len()).ok_or_else(unavailable)?;
            output.write_all(chunk).map_err(|_| unavailable())
        };
        match self {
            Self::Local(_) => return Err(invalid()),
            Self::Https(url) => {
                let mut response = super::http::client()?
                    .get(url.clone())
                    .send()
                    .await
                    .map_err(|_| unavailable())?;
                if response.status() != reqwest::StatusCode::OK
                    || response
                        .content_length()
                        .is_some_and(|n| n > MAX_BYTES as u64)
                {
                    return Err(unavailable());
                }
                while let Some(bytes) = response.chunk().await.map_err(|_| unavailable())? {
                    append(&bytes)?;
                }
            }
            #[cfg(feature = "opendal")]
            Self::Storage { operator, key } => {
                use futures_util::StreamExt;
                let mut stream = operator
                    .reader(key)
                    .await
                    .map_err(|_| unavailable())?
                    .into_bytes_stream(..)
                    .await
                    .map_err(|_| unavailable())?;
                while let Some(bytes) = stream.next().await {
                    append(&bytes.map_err(|_| unavailable())?)?;
                }
            }
        }
        if remaining == MAX_BYTES {
            return Err(unavailable());
        }
        Ok(())
    }
}

fn disabled() -> Error {
    err("E_BINDING", "file backend disabled in this build")
}

#[cfg(feature = "opendal")]
mod storage {
    use super::*;
    #[cfg(any(
        feature = "file-s3",
        feature = "file-gcs",
        feature = "file-oss",
        feature = "file-hdfs",
        feature = "file-sftp"
    ))]
    use opendal::services;
    use opendal::Operator;

    #[cfg(any(
        feature = "file-s3",
        feature = "file-gcs",
        feature = "file-oss",
        feature = "file-hdfs",
        feature = "file-sftp"
    ))]
    fn setting(name: &str) -> Result<Option<String>> {
        match std::env::var(name) {
            Ok(s) if !s.trim().is_empty() => Ok(Some(s)),
            Err(std::env::VarError::NotPresent) => Ok(None),
            _ => Err(invalid()),
        }
    }

    // Object store endpoints are host settings, independent of the bucket.
    // Never send signed requests over cleartext outside loopback.
    #[cfg(any(feature = "file-s3", feature = "file-gcs", feature = "file-oss"))]
    fn endpoint(name: &str) -> Result<Option<String>> {
        let Some(value) = setting(name)? else {
            return Ok(None);
        };
        let url = reqwest::Url::parse(&value).map_err(|_| invalid())?;
        if url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || !(url.scheme() == "https"
                || (url.scheme() == "http"
                    && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))))
        {
            return Err(invalid());
        }
        Ok(Some(value))
    }

    #[cfg(any(feature = "file-sftp", feature = "file-hdfs"))]
    fn alias(scheme: &str, host: &str) -> Result<String> {
        if !host.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
            return Err(invalid());
        }
        Ok(format!("CODEL_FILE_{scheme}_{host}").to_ascii_uppercase())
    }

    pub(super) fn open(scheme: &str, host: &str) -> Result<Operator> {
        #[cfg(any(feature = "file-s3", feature = "file-gcs", feature = "file-oss"))]
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            let _ = rustls::crypto::ring::default_provider().install_default();
        }
        opendal::install_default();
        match scheme {
            #[cfg(feature = "file-s3")]
            "s3" => {
                let mut builder = services::S3::default().bucket(host);
                if let Some(url) = endpoint("CODEL_FILE_S3_ENDPOINT")? {
                    builder = builder.endpoint(&url);
                }
                Operator::new(builder).map_err(|_| invalid())
            }
            #[cfg(feature = "file-gcs")]
            "gs" => {
                let mut builder = services::Gcs::default().bucket(host);
                if let Some(url) = endpoint("CODEL_FILE_GCS_ENDPOINT")? {
                    builder = builder.endpoint(&url);
                }
                if let Some(token) = setting("CODEL_FILE_GCS_TOKEN")? {
                    builder = builder.token(token);
                }
                Operator::new(builder).map_err(|_| invalid())
            }
            #[cfg(feature = "file-oss")]
            "oss" => {
                let url = endpoint("CODEL_FILE_OSS_ENDPOINT")?.ok_or_else(invalid)?;
                let mut builder = services::Oss::default().bucket(host).endpoint(&url);
                if let Some(style) = setting("CODEL_FILE_OSS_ADDRESSING_STYLE")? {
                    builder = builder.addressing_style(&style);
                }
                Operator::new(builder).map_err(|_| invalid())
            }
            #[cfg(feature = "file-sftp")]
            "sftp" => {
                let prefix = alias(scheme, host)?;
                let addr = setting(&format!("{prefix}_ENDPOINT"))?.ok_or_else(invalid)?;
                let key = setting(&format!("{prefix}_KEY"))?.ok_or_else(invalid)?;
                Operator::new(
                    services::Sftp::default()
                        .endpoint(&addr)
                        .key(&key)
                        .known_hosts_strategy("strict"),
                )
                .map_err(|_| invalid())
            }
            #[cfg(feature = "file-hdfs")]
            "hdfs" => {
                let prefix = alias(scheme, host)?;
                let addr = setting(&format!("{prefix}_ENDPOINT"))?.ok_or_else(invalid)?;
                let mut builder = services::HdfsNative::default().name_node(&addr);
                if let Some(user) = setting(&format!("{prefix}_USER"))? {
                    builder = builder.user(&user);
                }
                Operator::new(builder).map_err(|_| invalid())
            }
            _ => Err(disabled()),
        }
    }
}

#[test]
fn file_locations_separate_transport_from_format() {
    let path = |s: &str| Location::resolve(Path::new("/base"), Path::new(s));
    assert!(matches!(path("a.json"),Ok(Location::Local(p)) if p==Path::new("/base/a.json")));
    assert!(
        matches!(path("file:///tmp/list%20one.json"),Ok(Location::Local(p)) if p==Path::new("/tmp/list one.json"))
    );
    assert!(matches!(
        path("https://files.example/list"),
        Ok(Location::Https(_))
    ));
    for bad in [
        "ftp://example.org/file",
        "file://host/a",
        "https://user:pass@host/file",
        "s3://bucket/../foo",
        "s3://bucket/key//foo",
        "s3://bucket/%2e%2e/foo",
        "s3://bucket/",
        "sftp://bad:config/x",
        "oss://bucket/a?secret",
    ] {
        assert!(path(bad).is_err(), "{bad}");
    }
}

#[test]
fn disabled_uri_reports_the_exact_feature_without_credentials() {
    for (scheme, name) in [
        ("s3", "file-s3"),
        ("gs", "file-gcs"),
        ("sftp", "file-sftp"),
        ("oss", "file-oss"),
        ("hdfs", "file-hdfs"),
    ] {
        if super::require(name).is_ok() {
            continue;
        }
        let path = format!("{scheme}://private/example");
        let e = Location::resolve(Path::new("."), Path::new(&path))
            .err()
            .unwrap();
        assert_eq!(e.code, "E_BINDING");
        assert!(e.message.contains(name));
        assert!(!e.message.contains("private"));
    }
}
