use super::*;
use project::Set;
use runner::Run;
use sha2::{Digest, Sha256};
use std::io::{Cursor, Write};

pub fn download(set: &Set, run: &Run, kind: &str) -> Result<Vec<u8>> {
    let files = run.files(set);
    let policy = set.compile(&files)?;
    if kind == "patch" {
        let edits: Vec<_> = run
            .draft
            .iter()
            .filter(|(name, source)| set.files[*name] != **source)
            .map(|(file, after)| {
                let before = &set.files[file];
                let hash = format!("{:x}", Sha256::digest(before.as_bytes()));
                json!({"file":file,"before":before,"after":after,"sha256":hash})
            })
            .collect();
        let base = Policy::from_sources(&[&set.entry], &set.files[&set.input], &set.files)?;
        ensure!(
            !edits.is_empty()
                && base.revision()
                    != Policy::from_sources(&[&set.entry], &files[&set.input], &files)?.revision(),
            "no policy change"
        );
        return Ok(serde_json::to_vec_pretty(
            &json!({"revision":base.revision(),"edits":edits}),
        )?);
    }
    ensure!(
        matches!(kind, "project" | "test" | "strict"),
        "unknown download"
    );
    let record = &run.record;
    let raw = serde_json::to_vec(record)?;
    let checked: Record = codel::strict_json(&raw)?;
    policy.check_record_numbers(&raw, &["facts"], &checked)?;
    ensure!(
        codel::same_value(&policy.parse_facts(run.source.as_bytes())?, &checked.facts),
        "request mismatch"
    );
    let decision = policy.replay(&checked)?.result?;
    let pipeline = record
        .trace
        .iter()
        .find_map(|event| event["path"].get(0)?.as_str())
        .context("no pipeline")?;
    let entry = policy.inspect(Some(&format!("pipeline.{pipeline}")))?["node"]["source"].clone();
    let scenario = json!({"domain":run.domain,"case":run.case,"pipeline":pipeline,
        "source_pipeline":set.groups.iter().find(|g|codel_lang::items(&g["examples"]).iter().any(|e|e["id"]==run.case)).map(|g|&g["pipeline"]),
        "file":format!("policy/{}",entry.as_str().context("missing source")?)});
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let mut total = 0;
    let mut add = |name: &str, data: &[u8]| -> Result<()> {
        total += data.len();
        ensure!(total <= 32 << 20, "export exceeds 32 MiB");
        zip.start_file(name, zip::write::SimpleFileOptions::default())?;
        zip.write_all(data)?;
        Ok(())
    };
    for (name, src) in files {
        add(&format!("policy/{name}"), src.as_bytes())?;
    }
    let mut flags = format!(
        "--offline --no-daemon --policy policy --entry '{}' --input '{}'",
        set.entry.replace('\'', "'\\''"),
        set.input.replace('\'', "'\\''")
    );
    if let Some(catalog) = &set.catalog {
        add("catalog.json", &serde_json::to_vec(catalog)?)?;
        flags.push_str(" --catalog catalog.json");
        if set.input == "input-schema.yaml" && set.entry == "registry.yaml" {
            add(
                "replay.py",
                include_bytes!("../../../../web/example/replay.py"),
            )?;
            add(
                "replay.ts",
                include_bytes!("../../../../web/example/replay.ts"),
            )?;
        }
    }
    add("version.txt", env!("CARGO_PKG_VERSION").as_bytes())?;
    add("scenario.json", &serde_json::to_vec_pretty(&scenario)?)?;
    add("facts.json", run.source.as_bytes())?;
    add("record.json", &raw)?;
    add("expected.json", &serde_json::to_vec_pretty(&decision)?)?;
    add(
        "observations.json",
        &serde_json::to_vec(&record.observations)?,
    )?;
    add("as-of.txt", record.as_of.to_string().as_bytes())?;
    let replay = format!("codel replay {flags} --record record.json\n");
    add("replay.sh", replay.as_bytes())?;
    let mut guide = format!("# Codel offline replay\n\nRun from this directory. The record may contain sensitive input and internal reasons.\n\n    {replay}");
    if kind != "project" {
        add("request.json", run.source.as_bytes())?;
        if let Some(data) = fixture(&policy, record, &run.source) {
            let calls: Vec<_> = record
                .observations
                .iter()
                .map(|obs| {
                    let c = &obs.call;
                    json!({"kind":c.kind,"id":c.id,"binding":c.binding,"args":c.args})
                })
                .collect();
            let events: Vec<_> = record
                .trace
                .iter()
                .filter(|e| matches!(e["event"].as_str(), Some("rule" | "score" | "veto")))
                .collect();
            let mut assertion = json!({"id":"playground_regression","outcome":decision["outcome"]});
            if kind == "strict" {
                assertion = json!({"id":"playground_regression","exact_decision":decision,"resource_calls":calls,"rule_events":events});
            } else {
                if let Some(set) = decision.get("set") {
                    assertion["set"] = set.clone();
                }
                let actions: std::collections::BTreeSet<_> =
                    codel_lang::items(&decision["actions"])
                        .iter()
                        .filter_map(|a| a["action"].as_str())
                        .collect();
                if !actions.is_empty() {
                    assertion["required_actions"] = json!(actions);
                }
            }
            let suite = format!(
                r#"{{"schema_version":1,"as_of":{},"facts":{},"assertions":[{}]}}"#,
                record.as_of, run.source, assertion
            );
            let report = policy.verify_domain(&[], suite.as_bytes(), Some(&data))?;
            ensure!(
                report["passed"] == true,
                "regression suite self-check failed"
            );
            add("suite.json", suite.as_bytes())?;
            add("fixture.json", &data)?;
            guide.push_str(&format!(
                "\n    codel verify {flags} --suite suite.json --fixture fixture.json\n"
            ));
        } else {
            guide.push_str(
                "\nOnly ordered replay is available. A fixture cannot reproduce these responses.\n",
            );
        }
    }
    add("README.md", guide.as_bytes())?;
    Ok(zip.finish()?.into_inner())
}

fn fixture(policy: &Policy, record: &Record, source: &str) -> Option<Vec<u8>> {
    let mut responses = json!({});
    let mut calls = vec![];
    for obs in &record.observations {
        let call = &obs.call;
        let key = match call.kind.as_str() {
            "commit" => "commit".to_string(),
            "service" => format!("service.{}.{}", call.id, call.args["operation"].as_str()?),
            _ => format!("{}.{}", call.kind, call.id),
        };
        let value = obs.response.as_ref().ok()?;
        if responses.get(&key).is_some_and(|v| v != value) {
            return None;
        }
        responses[&key] = value.clone();
        calls.push(key);
    }
    let data =
        serde_json::to_vec(&json!({"as_of":record.as_of,"calls":calls,"responses":responses}))
            .ok()?;
    let check = codel::Fixtures::parse(&data)
        .ok()?
        .record_json(policy, source.as_bytes(), None, None)
        .ok()?;
    (check.result == record.result && check.observations == record.observations).then_some(data)
}
