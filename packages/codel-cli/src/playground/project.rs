use super::*;
use sha2::{Digest, Sha256};
use source::read;
use std::collections::BTreeSet;

pub struct Project {
    pub snapshot: String,
    pub info: V,
    pub sets: BTreeMap<String, Set>,
    pub as_of: i64,
}

pub struct Set {
    pub files: Files,
    pub input: String,
    pub entry: String,
    pub policy: Policy,
    pub catalog: Option<ResourceCatalog>,
    pub groups: Vec<V>,
    pub records: Files,
    pub fixture: Option<V>,
    // Keep the original YAML out of editable policy files and replay exports.
    pub resource_source: Option<String>,
    pub resource_config: Option<(PathBuf, V)>,
    display: V,
}

impl Project {
    pub fn new(origin: &str, sets: BTreeMap<String, Set>) -> Result<Self> {
        let mut digest = Sha256::new();
        let mut size = 0;
        let mut domains = vec![];
        for (id, set) in &sets {
            let display = &set.display;
            let domain = json!({"id":id,"title":display["title"].as_str().unwrap_or(id),
                "translations":display["translations"]==true,"order":display["order"],"groups":set.groups,
                "hasFixture":set.fixture.is_some(),"entry":set.entry,"input":set.input,"revision":set.policy.revision(),
                "catalogRevision":set.catalog.as_ref().map(ResourceCatalog::revision)});
            let bytes = serde_json::to_vec(&(&domain, &set.files, &set.records, &set.fixture))?;
            size += bytes.len() + set.resource_source.as_ref().map_or(0, String::len);
            ensure!(size <= 64 << 20, "project exceeds 64 MiB");
            digest.update(bytes);
            if let Some(source) = &set.resource_source {
                digest.update(source.as_bytes());
            }
            domains.push(domain);
        }
        domains.sort_by_key(|d| d["order"].as_u64().unwrap_or(u64::MAX));
        let snapshot = format!("{:x}", digest.finalize());
        let info = json!({"api":1,"origin":origin,"version":env!("CARGO_PKG_VERSION"),"snapshot":snapshot,
            "domains":domains,"fields":{},"capabilities":{"live":false,"delivery":false,"offline":true}});
        Ok(Self {
            snapshot,
            info,
            sets,
            as_of: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_secs() as i64,
        })
    }
}

impl Set {
    pub fn compile(&self, files: &Files) -> Result<Policy> {
        compile(files, &self.entry, &self.input, self.catalog.as_ref())
    }

    pub fn load(
        paths: &codel::PolicySetPaths,
        options: &Options,
        embedded: Option<String>,
    ) -> Result<Self> {
        let input = options.input.as_deref().unwrap_or("input-schema.yaml");
        let entry = &paths.entry;
        let mut files = codel::resolve_for_format(&paths.directory, entry)?;
        ensure!(
            ["resources.yaml", "bindings.yaml"]
                .iter()
                .all(|&name| !files.contains_key(name) && input != name),
            "resource configuration cannot be served as a policy file"
        );
        ensure!(!files.contains_key(input), "input schema overlaps policy");
        files.insert(input.into(), codel::read_source(&paths.directory, input)?);
        let tests = &paths.tests;
        let cases = read(&tests.join("cases.json"), false)?;
        let mut suite = cases.as_deref().map(codel::strict_json::<V>).transpose()?;
        let resource_source = match &paths.resources {
            Some(path) => Some(String::from_utf8(read(path, true)?.unwrap())?),
            None => embedded,
        };
        let mut resource_config = None;
        let catalog = if let Some(source) = &resource_source {
            let doc = codel::ResourceConfig::decode_yaml(source.as_bytes())?;
            let projection = codel::ResourceConfig::from_value(&doc)?.catalog();
            if let Some(path) = &paths.resources {
                // Offline action planning also needs the routing map.
                resource_config = Some((path.parent().unwrap_or(Path::new(".")).to_owned(), doc));
            }
            Some(projection)
        } else {
            suite
                .as_mut()
                .and_then(V::as_object_mut)
                .and_then(|doc| doc.remove("resource_contracts"))
                .map(ResourceCatalog::try_from)
                .transpose()?
        };
        let policy = compile(&files, entry, input, catalog.as_ref())?;
        let mut pipelines: BTreeSet<_> = policy
            .resources("pipeline")
            .map(|(id, _)| id.clone())
            .collect();
        let first = pipelines.first().context("no pipeline")?.clone();
        let fixture = {
            read(
                options
                    .fixture
                    .as_ref()
                    .unwrap_or(&tests.join("fixtures.json")),
                options.fixture.is_some(),
            )?
            .map(|b| -> Result<V> {
                codel::Fixtures::parse(&b)?;
                Ok(codel::strict_json(&b)?)
            })
            .transpose()?
        };
        let mut display = V::Null;
        let mut groups = if let Some(raw) = &cases {
            let mut doc = suite.take().context("missing cases")?;
            ensure!(doc.is_object(), "invalid cases.json");
            display = doc["display"].take();
            let rows = doc["groups"]
                .as_array_mut()
                .context("missing groups in cases.json")?;
            // Keep the original numeric tokens even for values outside JS's safe range.
            #[derive(serde::Deserialize)]
            struct Suite {
                groups: Vec<Group>,
            }
            #[derive(serde::Deserialize)]
            struct Group {
                examples: Vec<Example>,
            }
            #[derive(serde::Deserialize)]
            struct Example {
                request: Box<serde_json::value::RawValue>,
            }
            for (g, raw) in rows
                .iter_mut()
                .zip(serde_json::from_slice::<Suite>(raw)?.groups)
            {
                for (e, case) in g["examples"]
                    .as_array_mut()
                    .context("expected examples")?
                    .iter_mut()
                    .zip(raw.examples)
                {
                    ensure!(e.is_object() && e["request"].is_object(), "invalid example");
                    e["source"] = json!(case.request.get());
                }
            }
            std::mem::take(rows)
        } else {
            default_groups(tests, &first, fixture.as_ref())?
        };
        for g in &groups {
            let id = g["pipeline"].as_str().context("missing pipeline")?;
            ensure!(
                policy.resources("pipeline").any(|(p, _)| p == id),
                "unknown pipeline {id}"
            );
            pipelines.remove(id);
        }
        for id in pipelines {
            groups.push(json!({"pipeline":id,"examples":[{"name":"{}","blank":true,"request":{},"source":"{}"}]}));
        }
        let mut records = Files::new();
        let mut seen = BTreeSet::new();
        let mut record_bytes = 0;
        let dir = tests.join("records");
        ensure!(!dir.is_symlink(), "records cannot be a link");
        for (n, g) in groups.iter_mut().enumerate() {
            let id = g["pipeline"]
                .as_str()
                .context("invalid pipeline")?
                .to_string();
            let info = policy.inspect(Some(&format!("pipeline.{id}")))?;
            let node = &info["node"];
            let resources: BTreeSet<_> = codel_lang::items(&node["dependencies"])
                .iter()
                .filter_map(|s| s.as_str()?.split('.').next())
                .filter(|s| *s != "facts")
                .collect();
            g["source"] = node["source"].clone();
            g["resources"] = json!(resources);
            g["title_en"] = json!(g["title_en"]
                .as_str()
                .or(g["title"].as_str())
                .unwrap_or(&id));
            g["hint_en"] = json!(g["hint_en"].as_str().or(g["hint"].as_str()).unwrap_or(""));
            g["containers"] = json!([]);
            g["kafka"] = json!(false);
            g["stateful"] = json!(resources.contains("state"));
            let examples = g["examples"].as_array_mut().context("invalid examples")?;
            ensure!(!examples.is_empty(), "empty group");
            for (i, e) in examples.iter_mut().enumerate() {
                ensure!(
                    e["expected"].is_null() || e["expected"]["outcome"].is_string(),
                    "missing expected.outcome"
                );
                ensure!(e["id"].is_null() || e["id"].is_string(), "invalid case ID");
                e.as_object_mut().unwrap().remove("recorded");
                if let Some(key) = e["id"].as_str() {
                    ensure!(
                        safe_id(key) && seen.insert(key.to_owned()),
                        "invalid or duplicate case ID {key}"
                    );
                    if let Some(data) = read(&dir.join(format!("{key}.json")), false)? {
                        record_bytes += data.len();
                        ensure!(record_bytes <= 32 << 20, "recordings exceed 32 MiB");
                        records.insert(key.into(), String::from_utf8(data)?);
                        e["recorded"] = json!(true);
                    }
                } else {
                    e["id"] = json!(format!("@{}-{}", n + 1, i + 1));
                }
                e["name_en"] = json!(e["name_en"]
                    .as_str()
                    .or(e["name"].as_str())
                    .unwrap_or(e["id"].as_str().unwrap()));
                e["evidence"] = json!(if e["recorded"] == true {
                    "record"
                } else if fixture.is_some() {
                    "fixture"
                } else {
                    "offline"
                });
            }
        }
        Ok(Self {
            files,
            input: input.into(),
            entry: entry.clone(),
            policy,
            catalog,
            groups,
            records,
            fixture,
            resource_source,
            resource_config,
            display,
        })
    }
}

fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

fn compile(
    files: &Files,
    entry: &str,
    input: &str,
    catalog: Option<&ResourceCatalog>,
) -> Result<Policy> {
    let policy = Policy::from_sources(&[entry], &files[input], files)?;
    Ok(if let Some(cat) = catalog {
        policy.with_catalog(cat)?
    } else {
        policy
    })
}

fn default_groups(root: &Path, pipeline: &str, fixture: Option<&V>) -> Result<Vec<V>> {
    let Some(raw) = read(&root.join("request.json"), false)? else {
        return Ok(vec![]);
    };
    let request: V = codel::strict_json(&raw)?;
    let requests: Vec<Box<serde_json::value::RawValue>> = if request.is_array() {
        serde_json::from_slice(&raw)?
    } else {
        vec![serde_json::from_slice(&raw)?]
    };
    let expected = read(&root.join("expected.json"), false)?
        .map(|raw| codel::strict_json::<V>(&raw))
        .transpose()?;
    if let Some(exp) = &expected {
        ensure!(
            request.is_array() == exp.is_array()
                && exp.as_array().is_none_or(|a| a.len() == requests.len()),
            "request and expected shapes differ"
        );
    }
    let mut examples = vec![];
    for (i, r) in requests.iter().enumerate() {
        let facts: V = serde_json::from_str(r.get())?;
        ensure!(facts.is_object(), "request must be an object");
        let wanted = expected
            .as_ref()
            .map(|exp| if request.is_array() { &exp[i] } else { exp });
        examples.push(
            json!({"name":if request.is_array(){format!("request {}",i+1)}else{"baseline".into()},
            "request":facts,"source":r.get(),"expected":wanted}),
        );
        if let Some(suite) = fixture {
            for variant in codel_lang::items(&suite["cases"]) {
                let mut fields: BTreeMap<String, Box<serde_json::value::RawValue>> =
                    serde_json::from_str(r.get())?;
                for (key, value) in codel_lang::pairs(&variant["facts"]) {
                    fields.insert(key.clone(), serde_json::value::to_raw_value(value)?);
                }
                examples.push(json!({"name":variant["name"],"variant":variant["name"],"source":serde_json::to_string_pretty(&fields)?,
                    "request":fields,"expected":variant["expected"],"error":variant["error"]}));
            }
        }
    }
    ensure!(!examples.is_empty(), "empty requests");
    Ok(vec![json!({"pipeline":pipeline,"examples":examples})])
}
