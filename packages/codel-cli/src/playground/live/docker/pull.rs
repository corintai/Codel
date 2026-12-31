//! Read Docker Engine's layer events. The CLI omits byte counts without a TTY.
use super::*;

pub(super) fn image(
    run: &Run,
    socket: &str,
    driver: &str,
    image: &str,
    start: Instant,
) -> Result<()> {
    let began = Instant::now();
    #[cfg(unix)]
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        if handle
            .block_on(stream(run, socket, driver, image, start))
            .is_ok()
        {
            return Ok(());
        }
    }
    // Retain CLI support for older engines and registries requiring credential helpers.
    run.check()?;
    let remaining = 300u64.saturating_sub(began.elapsed().as_secs());
    ensure!(remaining > 0, "Image download timed out");
    command(
        docker(socket).args(["pull", image]),
        "",
        remaining,
        Some(run),
    )?;
    Ok(())
}

#[cfg(unix)]
async fn stream(
    run: &Run<'_>,
    socket: &str,
    driver: &str,
    image: &str,
    start: Instant,
) -> Result<()> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .unix_socket(
            socket
                .strip_prefix("unix://")
                .context("Expected local Docker socket")?
                .to_owned(),
        )
        .timeout(Duration::from_secs(300))
        .build()?;
    let (name, digest) = image.split_once('@').unwrap_or((image, ""));
    let (repo, tag) = name.rsplit_once(':').context("Missing image tag")?;
    let tag = if digest.is_empty() { tag } else { digest };
    let layers = std::cell::RefCell::new(BTreeMap::new());
    let mut pending = Vec::new();
    let download = async {
        let mut response = client
            .post("http://localhost/v1.47/images/create")
            .query(&[("fromImage", repo), ("tag", tag)])
            .send()
            .await?
            .error_for_status()?;
        while let Some(chunk) = response.chunk().await? {
            for part in chunk.split_inclusive(|b| *b == b'\n') {
                ensure!(
                    pending.len() + part.len() <= 1 << 20,
                    "Invalid Docker event"
                );
                pending.extend_from_slice(part);
                if pending.ends_with(b"\n") {
                    let event: V = serde_json::from_slice(&pending)?;
                    pending.clear();
                    ensure!(
                        event.get("error").is_none() && event.get("errorDetail").is_none(),
                        "Docker pull failed"
                    );
                    if event["status"]
                        .as_str()
                        .is_some_and(|s| s.starts_with("Status:"))
                    {
                        return Ok(());
                    }
                    record(&mut layers.borrow_mut(), &event);
                }
            }
        }
        anyhow::bail!("Incomplete Docker image stream")
    };
    tokio::pin!(download);
    // Small layers may go straight to "Download complete" without reporting
    // their sizes. Resolve their compressed sizes in parallel, never delaying a pull.
    let metadata = manifests(socket, image, repo);
    tokio::pin!(metadata);
    let mut sizes = None;
    let mut timer = tokio::time::interval(Duration::from_millis(200));
    let mut previous = V::Null;
    loop {
        tokio::select! {
            result = &mut download => return result,
            result = &mut metadata, if sizes.is_none() => sizes = Some(result.unwrap_or_default()),
            _ = timer.tick() => {
                run.check()?;
                let sample = snapshot(&layers.borrow(), sizes.as_deref().unwrap_or_default());
                if sample != previous {
                    run.sample(json!({"service":driver, "state":"pulling", "elapsed":elapsed(start), "download":sample}));
                    previous = sample;
                }
            }
        }
    }
}

type Sizes = BTreeMap<String, u64>;

async fn inspect(socket: &str, args: &[&str]) -> Result<V> {
    let output = tokio::process::Command::from(docker(socket))
        .args(args)
        .kill_on_drop(true)
        .stderr(Stdio::null())
        .output()
        .await?;
    ensure!(output.status.success(), "Docker metadata unavailable");
    Ok(serde_json::from_slice(&output.stdout)?)
}

// Fetch just the engine platform when Buildx is available. A verbose CLI
// inspection can take longer than the download on multi-platform images.
async fn platform_manifest(socket: &str, image: &str, repo: &str) -> Result<V> {
    let index = inspect(socket, &["buildx", "imagetools", "inspect", "--raw", image]).await?;
    let Some(entries) = index["manifests"].as_array() else {
        return Ok(index);
    };
    let arch = inspect(socket, &["version", "--format", "{{json .Server.Arch}}"]).await?;
    let digest = entries
        .iter()
        .find(|entry| {
            entry["platform"]["os"] == "linux" && entry["platform"]["architecture"] == arch
        })
        .and_then(|entry| entry["digest"].as_str())
        .filter(|digest| digest.strip_prefix("sha256:").is_some_and(valid_id))
        .context("No platform manifest")?;
    inspect(
        socket,
        &[
            "buildx",
            "imagetools",
            "inspect",
            "--raw",
            &format!("{repo}@{digest}"),
        ],
    )
    .await
}

async fn manifests(socket: &str, image: &str, repo: &str) -> Result<Vec<Sizes>> {
    let data = match platform_manifest(socket, image, repo).await {
        Ok(data) => data,
        Err(_) => inspect(socket, &["manifest", "inspect", "--verbose", image]).await?,
    };
    let entries = data
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(std::slice::from_ref(&data));
    Ok(entries
        .iter()
        .filter_map(|entry| {
            let layers = entry["layers"]
                .as_array()
                .or_else(|| entry["OCIManifest"]["layers"].as_array())
                .or_else(|| entry["SchemaV2Manifest"]["layers"].as_array())?;
            layers
                .iter()
                .map(|layer| {
                    let id = layer["digest"]
                        .as_str()?
                        .strip_prefix("sha256:")?
                        .get(..12)?;
                    Some((id.to_owned(), layer["size"].as_u64()?))
                })
                .collect::<Option<Sizes>>()
        })
        .collect())
}

#[derive(Default)]
struct Layer {
    current: u64,
    total: Option<u64>,
    complete: bool,
}

fn record(layers: &mut BTreeMap<String, Layer>, event: &V) {
    let (Some(id), Some(status)) = (event["id"].as_str(), event["status"].as_str()) else {
        return;
    };
    // Metadata blobs may also emit download updates. Only count announced layers.
    if matches!(status, "Pulling fs layer" | "Already exists") {
        layers.entry(id.to_owned()).or_default();
    }
    let Some(layer) = layers.get_mut(id) else {
        return;
    };
    match status {
        "Downloading" => {
            let detail = &event["progressDetail"];
            layer.current = layer
                .current
                .max(detail["current"].as_u64().unwrap_or_default());
            layer.total = detail["total"].as_u64().filter(|&n| n > 0).or(layer.total);
        }
        // Extraction progress is in seconds, not bytes.
        "Already exists" | "Download complete" | "Extracting" | "Pull complete" => {
            layer.complete = true
        }
        _ => {}
    }
}

fn snapshot(layers: &BTreeMap<String, Layer>, manifests: &[Sizes]) -> V {
    if layers.is_empty() {
        return V::Null;
    }
    // Match the actual engine's platform by layer digests, not the host CPU.
    let sizes = manifests
        .iter()
        .find(|m| m.len() == layers.len() && layers.keys().all(|id| m.contains_key(id)));
    let mut total = Some(0u64);
    let mut current = 0u64;
    let mut complete = 0;
    for (id, layer) in layers {
        let size = layer.total.or_else(|| sizes?.get(id).copied());
        total = total.and_then(|n| n.checked_add(size?));
        current = current.saturating_add(if layer.complete {
            complete += 1;
            size.unwrap_or(layer.current)
        } else {
            layer.current
        });
    }
    json!({"current":current,"total":total,"layers":layers.len(),"complete":complete})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_each_layer_once_and_ignores_extraction_units_and_config() {
        let mut layers = BTreeMap::new();
        for event in [
            json!({"id":"a","status":"Pulling fs layer"}),
            json!({"id":"b","status":"Already exists"}),
            json!({"id":"c","status":"Pulling fs layer"}),
            json!({"id":"config","status":"Downloading","progressDetail":{"current":10,"total":12}}),
            json!({"id":"config","status":"Download complete"}),
            json!({"id":"a","status":"Downloading","progressDetail":{"current":20,"total":40}}),
            json!({"id":"a","status":"Downloading","progressDetail":{"current":20,"total":40}}),
            json!({"id":"c","status":"Download complete"}),
        ] {
            record(&mut layers, &event);
        }
        assert_eq!(
            snapshot(&layers, &[]),
            json!({"current":20,"total":null,"layers":3,"complete":2})
        );
        let manifests = [
            Sizes::from([("x".into(), 40), ("b".into(), 5), ("c".into(), 55)]),
            Sizes::from([("a".into(), 40), ("b".into(), 5), ("c".into(), 15)]),
        ];
        assert_eq!(
            snapshot(&layers, &manifests),
            json!({"current":40,"total":60,"layers":3,"complete":2})
        );
        record(
            &mut layers,
            &json!({"id":"a","status":"Extracting","progressDetail":{"current":1,"units":"s"}}),
        );
        assert_eq!(snapshot(&layers, &manifests)["current"], 60);
    }

    #[test]
    fn engine_totals_work_without_a_registry_manifest() {
        let mut layers = BTreeMap::new();
        for id in ["a", "b"] {
            record(&mut layers, &json!({"id":id,"status":"Pulling fs layer"}));
        }
        record(
            &mut layers,
            &json!({"id":"a","status":"Downloading","progressDetail":{"current":2,"total":8}}),
        );
        record(
            &mut layers,
            &json!({"id":"b","status":"Downloading","progressDetail":{"current":3,"total":12}}),
        );
        assert_eq!(
            snapshot(&layers, &[]),
            json!({"current":5,"total":20,"layers":2,"complete":0})
        );
    }
}
