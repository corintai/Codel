use super::*;
use codel::{backtest::*, err, Result};

fn invoke(root: &Path, out: &str, args: &[&str], status: i32) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_codel"))
        .current_dir(root)
        .args([
            "backtest",
            "--policy",
            "new",
            "--dataset",
            "input",
            "--output",
            out,
            "--progress",
            "jsonl",
        ])
        .args(args)
        .output()
        .unwrap();
    if status != 0 {
        assert!(!root.join(out).exists());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("\"evaluate\""));
    }
    check(output, status)
}

fn write_policy(root: &Path, dir: &str, doc: &str, schema: &str) -> Policy {
    let path = root.join(dir);
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("registry.yaml"), doc).unwrap();
    fs::write(path.join("input-schema.yaml"), schema).unwrap();
    Policy::load_repository(&path).unwrap()
}

fn event(id: &str, facts: Value, observations: Vec<EventObservation>) -> EventRow {
    EventRow {
        id: id.into(),
        facts,
        as_of: 1000,
        observations,
    }
}
fn freeze(position: usize, response: Result<Value>) -> EventReply {
    EventReply {
        position,
        matching: Matching::Ordered,
        reply: FrozenReply {
            source: Source::Historical,
            source_id: format!("source-{position}"),
            available_at: Some(999),
            response,
        },
    }
}
fn save(root: &Path, rows: &[EventRow]) {
    let mut f = fs::File::create(root.join("input")).unwrap();
    for row in rows {
        let mut v = json!(row);
        v["schema_version"] = json!(1);
        v["kind"] = json!("event");
        writeln!(f, "{v}").unwrap();
    }
}

struct Run {
    pairs: Vec<Value>,
    errors: Vec<Value>,
    summary: Value,
    manifest: Value,
    coverage: Value,
    transitions: Value,
}

// Exercise the typed SDK and CLI separately, with only the frozen dataset.
// Compare every row and all reductions, then verify the publication.
fn run_events_both(root: &Path, out: &str, rows: &[EventRow], args: &[&str]) -> Run {
    save(root, rows);
    let candidate = Policy::load_repository(&root.join("new")).unwrap();
    let baseline = args
        .windows(2)
        .find(|w| w[0] == "--baseline")
        .map(|w| Policy::load_repository(&root.join(w[1])).unwrap());
    let mut plan = EventPlan::new(&candidate);
    plan.baseline = baseline.as_ref();
    plan.allow_mock = args.contains(&"--allow-mock");
    if args.contains(&"--project-facts") {
        plan.input_mode = InputMode::Project;
    }
    plan.workers = 3;
    let mut sdk = vec![];
    let reports = run_events(
        plan,
        rows.iter().cloned().map(Ok),
        |r| {
            sdk.push(json!(r));
            Ok(())
        },
        |_| {},
        || false,
    )
    .unwrap();
    invoke(root, out, args, 0);
    let dir = root.join(out);
    let result = Run {
        pairs: lines(&fs::read(dir.join("decisions.jsonl")).unwrap()),
        errors: lines(&fs::read(dir.join("errors.jsonl")).unwrap()),
        summary: read(&dir.join("summary.json")),
        coverage: read(&dir.join("coverage.json")),
        transitions: read(&dir.join("transitions.json")),
        manifest: read(&dir.join("manifest.json")),
    };
    assert_eq!(result.pairs, sdk);
    assert_eq!(result.pairs.len(), rows.len());
    let mut failures = result.errors.iter();
    for (i, (pair, input)) in result.pairs.iter().zip(rows).enumerate() {
        assert_eq!(pair["index"], i);
        assert_eq!(pair["id"], input.id);
        assert_eq!(pair["as_of"], input.as_of);
        for name in ["baseline", "candidate"] {
            if pair.get(name).is_some() && pair[name]["status"] != "ok" {
                let error = failures.next().unwrap();
                assert_eq!(error["index"], i);
                assert_eq!(error["side"], name);
                assert_eq!(error["code"], pair[name]["code"]);
            }
        }
    }
    assert!(failures.next().is_none());
    for file in result.pairs.iter().chain(&result.errors).chain([
        &result.manifest,
        &result.transitions,
        &result.coverage,
        &result.summary,
    ]) {
        assert_eq!(file["schema_version"], 1);
    }
    assert_eq!(result.summary, reports.summary);
    assert_eq!(result.coverage, reports.coverage);
    assert_eq!(result.transitions, reports.transitions);
    let manifest = &result.manifest;
    assert_eq!(manifest["dataset_kind"], "event");
    assert_eq!(manifest["row_count"], rows.len());
    assert_eq!(manifest["dataset_sha256"], digest(&root.join("input")));
    assert_eq!(manifest["limits"], json!(codel::ExecutionLimits::default()));
    assert_eq!(manifest["files"].as_object().unwrap().len(), 5);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 6);
    for (name, hash) in manifest["files"].as_object().unwrap() {
        assert_eq!(hash.as_str().unwrap(), digest(&dir.join(name)));
    }
    result
}
const BOTH: &[&str] = &["--baseline", "old"];

#[test]
fn e1_two_quotes_and_single_policy() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let risk = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/policies/risk");
    for dir in ["new", "old"] {
        copy(&risk, &root.join(dir));
    }
    let path = root.join("new/rules/term-premium.yaml");
    fs::write(
        &path,
        fs::read_to_string(&path).unwrap().replace("+ 100", "+ 125"),
    )
    .unwrap();
    let rows = [24, 12].map(|term| {
        event(
            &format!("q{term}"),
            json!({"operation":"credit.rate","grade":"B","term_months":term}),
            vec![],
        )
    });
    let r = run_events_both(root, "paired", &rows, BOTH);
    assert_eq!(r.summary["changed"], 1);
    assert_eq!(r.summary["unchanged"], 1);
    assert_eq!(r.pairs[0]["baseline"]["decision"]["set"]["rate_bps"], 650);
    assert_eq!(r.pairs[0]["candidate"]["decision"]["set"]["rate_bps"], 675);
    assert_eq!(r.pairs[1]["candidate"]["decision"]["set"]["rate_bps"], 550);
    assert_eq!(
        r.transitions["pairs"],
        json!([{"from":"APPROVE","to":"APPROVE","count":2}])
    );
    let single = run_events_both(root, "one", &rows, &[]);
    assert_eq!(single.summary["candidate"]["ok"], 2);
    assert_eq!(single.manifest["evidence_tier"], "historical_event");
    assert_eq!(r.manifest["evidence_tier"], "historical_event");
}

fn parallel(root: &Path) -> (Policy, EventRow) {
    copy(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/policies/parallel-table"),
        &root.join("new"),
    );
    let p = Policy::load_repository(&root.join("new")).unwrap();
    let facts = json!({"amount":10});
    let resolve = |call: &Call| {
        assert_eq!(call.as_of, 1000);
        if call.args["operation"] == "credit" {
            assert_eq!(call.args["params"]["amount"], 10);
            Err(err("E_TIMEOUT", "private provider detail"))
        } else {
            assert_eq!(call.args["params"]["months"], 6);
            Ok(json!({"status":200,"body":{"monthly":20000}}))
        }
    };
    let direct = p.record(facts.clone(), 1000, &resolve);
    let observations = prepare_event_observations(&EventPlan::new(&p), &facts, 1000, |call, n| {
        assert_eq!(n, 0);
        Ok(Some(freeze(
            usize::from(call.args["operation"] == "income"),
            resolve(call),
        )))
    })
    .unwrap();
    assert_eq!(
        direct.observations,
        observations
            .iter()
            .map(|e| e.observation.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(direct.result.unwrap()["outcome"], "REVIEW");
    (p, event("timeout", facts, observations))
}

#[test]
fn e2_e8_atomic_parallel_gap_single_policy_and_reproducibility() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let (_, ok) = parallel(root);
    let mut gap = ok.clone();
    gap.id = "gap".into();
    gap.observations.remove(0);
    let mut unavailable = ok.clone();
    unavailable.id = "unknown".into();
    unavailable.observations[1].observation.response = Err(err("E_AS_OF_UNAVAILABLE", "sensitive"));
    let r = run_events_both(
        root,
        "missing",
        &[unavailable, gap.clone(), ok.clone()],
        &[],
    );
    for (i, code) in ["E_AS_OF_UNAVAILABLE", "E_INCOMPARABLE"].iter().enumerate() {
        assert_eq!(r.pairs[i]["candidate"]["observations_used"], json!([]));
        assert_eq!(r.pairs[i]["status"], "missing");
        assert!(r.pairs[i]["candidate"].get("decision").is_none());
        assert_eq!(&r.errors[i]["code"], code);
    }
    assert_eq!(r.pairs[2]["candidate"]["decision"]["outcome"], "REVIEW");
    assert_eq!(
        r.coverage["candidate"]["steps"]["requests"]["step/pricing/collect"],
        1
    );
    let rows = [ok, event("bad", json!({}), vec![]), gap];
    let single = run_events_both(root, "single", &rows, &["--workers", "1"]);
    let multi = run_events_both(root, "multi", &rows, &["--workers", "4"]);
    assert_eq!(single.manifest["files"], multi.manifest["files"]);
    for (pair, status) in single.pairs.iter().zip(["ok", "error", "missing"]) {
        assert_eq!(pair["status"], status);
        assert!(pair.get("diff").is_none() && pair.get("baseline").is_none());
    }
    assert_eq!(single.errors.len(), 2);
    assert!(single.errors.iter().all(|e| e["side"] == "candidate"));
    for (key, n) in [("total", 3), ("error", 1), ("missing", 1), ("blocked", 0)] {
        assert_eq!(single.summary[key], n);
    }
    for key in [
        "comparable",
        "incomparable",
        "changed",
        "unchanged",
        "outcome_changed",
        "compatibility",
    ] {
        assert_eq!(single.summary.get(key), Some(&Value::Null));
    }
    for v in [&single.summary, &single.coverage, &single.manifest] {
        assert!(v.get("baseline").is_none());
    }
    assert_eq!(
        single.transitions,
        json!({"schema_version":1,"pairs":[],"before":{},"after":{}})
    );
}

#[test]
fn e3_e6_validate_skipped_observations_and_options_before_execution() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let (p, ok) = parallel(root);
    let mut skipped = ok.clone();
    skipped.id = "skip".into();
    skipped.facts = json!({"amount":0});
    for change in 0..5 {
        let mut bad = skipped.clone();
        let e = &mut bad.observations[0];
        match change {
            0 => e.available_at = Some(1001),
            1 => e.observation.call.as_of = 999,
            2 => e.observation.call.args["operation"] = json!("unknown"),
            3 => e.source_id.clear(),
            _ => e.available_at = None,
        }
        save(root, &[ok.clone(), bad]);
        let d = invoke(root, "bad", &[], 1);
        assert_eq!(d["code"], "E_DATASET");
        assert_eq!(d["line"], 2);
        assert_eq!(d["file"], "input");
    }
    skipped.observations[0].source = Source::Mock;
    skipped.observations[0].available_at = None;
    save(root, std::slice::from_ref(&skipped));
    assert_eq!(invoke(root, "no", &[], 1)["code"], "E_DATASET");
    for args in [
        ["--supplement", "extra"],
        ["--initial-state", "empty"],
        ["--workers", "65"],
    ] {
        assert_eq!(invoke(root, "bad", &args, 2)["code"], "E_USAGE");
    }
    let r = run_events_both(root, "allowed", &[skipped], &["--allow-mock"]);
    assert_eq!(r.manifest["allow_mock"], true);
    assert_eq!(r.manifest["evidence_tier"], "synthetic_mixed");
    assert_eq!(r.pairs[0]["candidate"]["observations_used"], json!([]));
    dataset(root, &p.record(json!({"amount":0}), 1000, &Unbound), 1);
    assert_eq!(invoke(root, "bad", &[], 2)["code"], "E_USAGE");
    for flag in ["--allow-mock", "--project-facts", "--workers=1"] {
        assert_eq!(
            invoke(root, "bad", &["--baseline", "new", flag], 2)["code"],
            "E_USAGE"
        );
    }
}

const SCHEMA: &str = "name: example\nfields: {amount: {type: INTEGER, required: true}}";
const SIMPLE: &str = r#"codel: "0.1"
registry: [{pipeline: check, when: "true"}]
pipeline:
  id: check
  decision:
    - default: true
      results: {outcome: APPROVE}
"#;
fn condition(expr: &str) -> String {
    SIMPLE.replace(
        "    - default:",
        &format!("    - when: {expr}\n      results: {{outcome: DECLINE}}\n    - default:"),
    )
}

#[test]
fn e3_time_window_proof_and_freshness_error() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let policy = condition("facts.amount > 0 && feature.total > 1")
        + r#"feature:
  - id: total
    from: payments
    aggregate:
      method: COUNT
      by: {amount: "${facts.amount}"}
      where: 'status in ["paid", "complete"]'
      window: {size: 24h, on: at}
      available_at: visible
"#;
    let p = write_policy(root, "new", &policy, SCHEMA);
    let plan = EventPlan::new(&p);
    let facts = json!({"amount":10});
    let raw = json!([
        {"amount":10,"status":"paid","at":"1970-01-01T00:16:39Z","visible":999},
        {"amount":10,"status":"paid","at":"1970-01-01T00:16:39Z","visible":"1970-01-01T00:16:40.800Z"}
    ]);
    let mut data = vec![];
    for (id, response) in [
        ("late", Ok(raw.clone())),
        ("stale", Err(err("E_FEATURE_FRESHNESS", "private"))),
    ] {
        let direct = p.record(facts.clone(), 1000, &|_: &Call| response.clone());
        let entries = prepare_event_observations(&plan, &facts, 1000, |c, _| {
            assert_eq!(c, &direct.observations[0].call);
            Ok(Some(freeze(0, response.clone())))
        })
        .unwrap();
        assert_eq!(entries[0].observation, direct.observations[0]);
        if id == "stale" {
            assert_eq!(direct.result.unwrap_err().code, "E_FEATURE_FRESHNESS");
        } else {
            assert_eq!(direct.result.unwrap()["outcome"], "APPROVE");
        }
        data.push(event(id, facts.clone(), entries));
    }
    let missing = prepare_event_observations(&plan, &facts, 1000, |_, _| Ok(None)).unwrap();
    data.push(event("gap", facts, missing));
    data.push(event("skipped", json!({"amount":0}), vec![]));
    let r = run_events_both(root, "run", &data, &[]);
    assert_eq!(r.pairs[0]["candidate"]["decision"]["outcome"], "APPROVE");
    assert_eq!(r.pairs[1]["candidate"]["code"], "E_FEATURE_FRESHNESS");
    assert_eq!(r.pairs[2]["status"], "missing");
    assert_eq!(r.pairs[3]["status"], "ok");
}

#[test]
fn e4_veto_repeat_miss_guard_and_invalid_peer() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let doc = r#"codel: "0.1"
registry: [{pipeline: check, when: "true"}]
rule:
  - {id: miss, when: "facts.amount < 0"}
  - {id: hit, when: "facts.amount > 0"}
  - {id: unreachable, when: "true"}
ruleset: {id: stop, mode: VETO, rules: [miss, hit, unreachable]}
pipeline:
  id: check
  step:
    - {id: veto, ruleset: stop, next: again}
    - {id: again, rule: hit, next: guarded}
    - {id: guarded, rule: unreachable, when: "facts.amount < 0", next: end}
  decision:
    - default: true
      results: {outcome: DECLINE}
"#;
    write_policy(root, "old", SIMPLE, "name: example\nfields: {}");
    write_policy(root, "new", doc, SCHEMA);
    let r = run_events_both(
        root,
        "run",
        &[event("v", json!({"amount":1}), vec![])],
        BOTH,
    );
    assert_eq!(r.errors[0]["code"], "E_INPUT_SCHEMA");
    assert!(r.pairs[0].get("diff").is_none());
    assert_eq!(r.transitions["pairs"], json!([]));
    assert_eq!(r.pairs[0]["candidate"]["hits"], json!(["hit", "hit"]));
    let cov = &r.coverage["candidate"];
    assert_eq!(cov["rules"]["matched"]["rule/hit"], 1);
    assert_eq!(cov["rules"]["requests"]["rule/miss"], 1);
    assert_eq!(cov["rules"]["matched"]["rule/miss"], 0);
    assert_eq!(cov["rules"]["requests"]["rule/unreachable"], 0);
    assert_eq!(cov["steps"]["requests"]["step/check/guarded"], 0);
    assert_eq!(r.coverage["baseline"]["decision"]["covered"], 0);
}

fn services(keys: &[&str], parallel: bool) -> String {
    let steps = if parallel {
        let members = keys
            .iter()
            .enumerate()
            .map(|(i, k)| format!("{{id: s{i}, service: s.get, params: {{key: {k}}}}}"))
            .collect::<Vec<_>>()
            .join(", ");
        format!("    - {{id: collect, parallel: [{members}], next: end}}")
    } else {
        keys.iter()
            .enumerate()
            .map(|(i, k)| {
                let next = if i + 1 == keys.len() {
                    "end".to_string()
                } else {
                    format!("s{}", i + 1)
                };
                format!("    - {{id: s{i}, service: s.get, params: {{key: {k}}}, next: {next}}}")
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    SIMPLE.replace("  decision:", &format!("  step:\n{steps}\n  decision:"))
        + r#"service:
  - id: s
    from: s
    operation:
      - {id: get, read_only: true, response: {fields: {score: INTEGER}}}
"#
}
fn service_reply(i: usize) -> EventReply {
    freeze(i, Ok(json!({"status":200,"body":{"score":i+1}})))
}

#[test]
fn e5_ambiguity_is_atomic_and_reports_physical_indices() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for (keys, out, indices) in [
        (["A", "A"], "repeated", json!([0, 1])),
        (["A", "B"], "unique", json!([1, 2])),
    ] {
        let p = write_policy(root, "new", &services(&keys, true), SCHEMA);
        let facts = json!({"amount":1});
        let mut i = 0;
        let mut entries = prepare_event_observations(&EventPlan::new(&p), &facts, 1000, |_, _| {
            i += 1;
            Ok(Some(service_reply(i - 1)))
        })
        .unwrap();
        let good = event("ok", facts.clone(), entries.clone());
        let mut conflict = entries[1].clone();
        conflict.observation.response = service_reply(2).reply.response;
        entries.push(conflict);
        let r = run_events_both(root, out, &[good, event("ambiguous", facts, entries)], &[]);
        assert_eq!(r.pairs[0]["candidate"]["observations_used"], json!([0, 1]));
        assert_eq!(r.pairs[1]["candidate"]["observations_used"], json!([]));
        for d in [&r.pairs[1]["candidate"], &r.errors[0]] {
            assert_eq!(d["candidate_indices"], indices);
            assert_eq!(d["reason"], "ambiguous_observation");
        }
    }
}

#[test]
fn e7_union_of_both_revisions_and_only_actual_consumption() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let model = r#"model:
  - id: m
    from: m
    revision: "v1"
    params: {amount: facts.amount}
    fields: {score: INTEGER}
"#;
    let base = condition("facts.amount in list.denied || model.m.score > 5")
        + model
        + "list: [{id: denied, from: denied, match_type: EXACT}]\n";
    let old = write_policy(root, "old", &base, SCHEMA);
    let new = write_policy(
        root,
        "new",
        &(condition("model.m.score > 5") + &model.replace("v1", "v2")),
        SCHEMA,
    );
    let facts = json!({"amount":1});
    let mut plan = EventPlan::new(&new);
    plan.baseline = Some(&old);
    let mut obs = prepare_event_observations(&plan, &facts, 1000, |c, _| {
        let mut e = if c.kind == "list" {
            freeze(0, Ok(json!(false)))
        } else {
            freeze(
                if c.declaration["revision"] == "v1" {
                    1
                } else {
                    2
                },
                Ok(json!({"score":1})),
            )
        };
        e.matching = Matching::Snapshot;
        Ok(Some(e))
    })
    .unwrap();
    let both = event("both", facts.clone(), obs.clone());
    let latest = obs.pop().unwrap();
    let r = run_events_both(
        root,
        "paired",
        &[both, event("missing", facts.clone(), obs)],
        BOTH,
    );
    let first = &r.pairs[0];
    assert_eq!(first["baseline"]["observations_used"], json!([0, 1]));
    assert_eq!(first["candidate"]["observations_used"], json!([2]));
    assert_eq!(
        first["candidate"]["evidence_used"][0]["source_id"],
        "source-2"
    );
    assert_eq!(first["diff"]["changed"], false);
    assert_eq!(first["diff"]["observations_changed"], true);
    assert_eq!(first["diff"]["source_substituted"], true);
    assert_eq!(r.pairs[1]["baseline"]["status"], "ok");
    assert_eq!(r.pairs[1]["candidate"]["status"], "missing");
    let mut unused = latest.clone();
    unused.observation.call.args["amount"] = json!(2);
    let same = run_events_both(
        root,
        "same",
        &[event("same", facts, vec![unused, latest])],
        &["--baseline", "new"],
    );
    assert_eq!(same.pairs[0]["baseline"]["observations_used"], json!([1]));
    assert_eq!(same.pairs[0]["candidate"]["observations_used"], json!([1]));
}

#[test]
fn e9_state_and_commits_are_local_to_the_event() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let doc = SIMPLE.replace(
        "  decision:",
        r#"  step:
    - {id: add, state: strikes, operation: INCREMENT, value: 1, next: end}
  decision:"#,
    ) + "state: [{id: strikes, from: strikes, key: facts.user, value_type: INTEGER}]\n";
    let p = write_policy(
        root,
        "new",
        &doc,
        "name: example\nfields: {user: {type: STRING, required: true}}",
    );
    let mut rows = [1000, 1001].map(|time| {
        let facts = json!({"user":"A"});
        let entries = prepare_event_observations(&EventPlan::new(&p), &facts, time, |call, _| {
            assert_eq!(call.as_of, time);
            Ok(Some(match call.kind.as_str() {
                "state" => freeze(0, Ok(json!({"found":false}))),
                "commit" => {
                    assert_eq!(call.args[0]["value"], 1);
                    freeze(1, Ok(json!({"committed":true})))
                }
                _ => panic!("unexpected call"),
            }))
        })
        .unwrap();
        EventRow {
            as_of: time,
            ..event(&time.to_string(), facts, entries)
        }
    });
    let run = run_events_both(root, "both", &rows, &[]);
    for r in run.pairs {
        assert_eq!(r["candidate"]["observations_used"], json!([0, 1]));
        assert_eq!(r["status"], "ok");
    }
    let commit = &mut rows[1].observations[1].observation;
    commit.response = Ok(json!({"committed":false}));
    let run = run_events_both(root, "rejected", &rows, &[]);
    assert_eq!(run.pairs[1]["status"], "error");
    assert_eq!(run.errors[0]["code"], "E_STATE_COMMIT");
    rows[1].observations[1].observation.call.args[0]["value"] = json!("bad type");
    save(root, &rows);
    assert_eq!(invoke(root, "invalid", &[], 1)["code"], "E_DATASET");
    rows[1].observations.pop();
    let run = run_events_both(root, "gap", &rows, &[]);
    assert_eq!(run.pairs[0]["status"], "ok");
    assert_eq!(run.pairs[1]["status"], "missing");
    assert_eq!(run.errors[0]["code"], "E_INCOMPARABLE");
    rows[1].observations[0].matching = Matching::Snapshot;
    save(root, &rows);
    assert_eq!(invoke(root, "bad", &[], 1)["code"], "E_DATASET");
}

#[test]
fn e9_separate_numeric_normalization() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let doc = services(&[r#""${facts.x}""#], false);
    let schema = SCHEMA.replace("amount", "x");
    let old = write_policy(root, "old", &doc, &schema);
    let new = write_policy(root, "new", &doc, &schema.replace("INTEGER", "NUMBER"));
    let mut plan = EventPlan::new(&new);
    plan.baseline = Some(&old);
    let facts = json!({"x":1});
    let entries = prepare_event_observations(&plan, &facts, 1000, |call, _| {
        Ok(Some(service_reply(usize::from(
            call.args["params"]["key"].is_f64(),
        ))))
    })
    .unwrap();
    assert_eq!(facts, json!({"x":1}));
    assert_eq!(entries[0].observation.call.args["params"]["key"], json!(1));
    assert_eq!(
        entries[1].observation.call.args["params"]["key"],
        json!(1.0)
    );
    let r = run_events_both(root, "norm", &[event("numbers", facts, entries)], BOTH);
    assert_eq!(r.pairs[0]["baseline"]["observations_used"], json!([0]));
    assert_eq!(r.pairs[0]["candidate"]["observations_used"], json!([1]));
}

#[test]
fn e10_project_declared_fields_before_validating_each_side() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let new_schema="name: example\nfields:\n  amount: {type: INTEGER, required: true}\n  device_id: {type: STRING, required: true}";
    let doc = condition(r#"facts.device_id == "D001""#);
    write_policy(root, "old", SIMPLE, SCHEMA);
    write_policy(root, "new", &doc, new_schema);
    let rows = [
        event("known", json!({"amount":15000,"device_id":"D001"}), vec![]),
        event("missing", json!({"amount":15000}), vec![]),
        event("wrong", json!({"amount":15000,"device_id":1}), vec![]),
    ];
    let strict = run_events_both(root, "strict", &rows, BOTH);
    assert_eq!(strict.pairs[0]["baseline"]["code"], "E_INPUT_SCHEMA");
    assert_eq!(
        strict.pairs[0]["candidate"]["decision"]["outcome"],
        "DECLINE"
    );
    let flags = &["--baseline", "old", "--project-facts"];
    let run = run_events_both(root, "project", &rows, flags);
    assert_eq!(run.manifest["input_mode"], "project");
    let first = &run.pairs[0];
    assert_eq!(first["baseline"]["decision"]["outcome"], "APPROVE");
    assert_eq!(first["candidate"]["decision"]["outcome"], "DECLINE");
    assert_eq!(first["baseline"]["input_fields"], json!(["/amount"]));
    assert_eq!(
        first["candidate"]["input_fields"],
        json!(["/amount", "/device_id"])
    );
    for r in &run.pairs[1..] {
        assert_eq!(r["baseline"]["status"], "ok");
        assert_eq!(r["candidate"]["code"], "E_INPUT_SCHEMA");
    }
    let nested="name: example\nfields:\n  context:\n    type: OBJECT\n    required: true\n    fields:\n      amount: {type: INTEGER, required: true}";
    write_policy(root, "old", SIMPLE, nested);
    write_policy(root, "new", SIMPLE, &nested.replace("amount", "count"));
    let nested = event(
        "nested",
        json!({"context":{"amount":1,"count":2,"unused":3}}),
        vec![],
    );
    let run = run_events_both(root, "nested", &[nested], flags);
    assert_eq!(run.summary["comparable"], 1);
    assert_eq!(
        run.pairs[0]["baseline"]["input_fields"],
        json!(["/context", "/context/amount"])
    );
    assert_eq!(
        run.pairs[0]["candidate"]["input_fields"],
        json!(["/context", "/context/count"])
    );
}

#[test]
fn e11_matching_order_exhaustion_and_conflicts() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let old = write_policy(root, "old", &services(&["A", "B"], false), SCHEMA);
    let new = write_policy(root, "new", &services(&["B", "A"], false), SCHEMA);
    let mut plan = EventPlan::new(&new);
    plan.baseline = Some(&old);
    let facts = json!({"amount":10});
    let mut entries = prepare_event_observations(&plan, &facts, 1000, |call, _| {
        let mut e = service_reply(usize::from(call.args["params"]["key"] == "B"));
        e.matching = Matching::Snapshot;
        Ok(Some(e))
    })
    .unwrap();
    let snapshots = event("snapshots", facts.clone(), entries.clone());
    for e in &mut entries {
        e.matching = Matching::Ordered;
    }
    let mut ordered = event("ordered", facts.clone(), entries);
    let r = run_events_both(root, "order", &[snapshots.clone(), ordered.clone()], BOTH);
    assert_eq!(r.pairs[0]["baseline"]["observations_used"], json!([0, 1]));
    assert_eq!(r.pairs[0]["candidate"]["observations_used"], json!([1, 0]));
    assert_eq!(r.pairs[0]["diff"]["observations_changed"], true);
    assert_eq!(r.pairs[0]["diff"]["source_substituted"], false);
    assert_eq!(r.pairs[1]["candidate"]["reason"], "unrecorded_call");
    ordered.observations.push(snapshots.observations[0].clone());
    save(root, &[ordered]);
    assert_eq!(invoke(root, "mixed", BOTH, 1)["code"], "E_DATASET");
    write_policy(root, "new", &services(&["A", "A"], false), SCHEMA);
    let r = run_events_both(root, "twice", &[snapshots], &[]);
    assert_eq!(r.pairs[0]["candidate"]["observations_used"], json!([0]));
    assert_eq!(r.errors[0]["reason"], "unrecorded_call");

    let doc = condition("facts.amount in list.denied")
        + "list: [{id: denied, from: denied, match_type: EXACT}]\n";
    let p = write_policy(root, "new", &doc, SCHEMA);
    let mut entries = prepare_event_observations(&EventPlan::new(&p), &facts, 1000, |_, _| {
        let mut e = freeze(0, Ok(json!(false)));
        e.matching = Matching::Snapshot;
        Ok(Some(e))
    })
    .unwrap();
    let mut other = entries[0].clone();
    other.source_id = "different".into();
    entries.push(other);
    let r = run_events_both(root, "conflict", &[event("conflict", facts, entries)], &[]);
    assert_eq!(r.errors[0]["reason"], "ambiguous_observation");
    assert_eq!(r.errors[0]["candidate_indices"], json!([0, 1]));
}

#[test]
fn c3_mapped_service_parity_and_no_live_fallback_or_action_dispatch() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let p = Policy::load_repository(example()).unwrap();
    let original = fixture();
    // The adapter gets a logical reply after the host maps the frozen source.
    let frozen = json!({"identity":{"verification":"unavailable"}});
    let mut index = 0;
    let observations = prepare_event_observations(
        &EventPlan::new(&p),
        &original.facts,
        original.as_of,
        |call, _| {
            let obs = &original.observations[index];
            assert_eq!(call, &obs.call);
            let response = if call.kind == "service" {
                Ok(json!({"status":200,"body":{"status":frozen["identity"]["verification"]}}))
            } else {
                obs.response.clone()
            };
            let reply = freeze(index, response);
            index += 1;
            Ok(Some(reply))
        },
    )
    .unwrap();
    assert_eq!(index, 2);
    let direct = p.record(original.facts.clone(), original.as_of, &|call: &Call| {
        observations
            .iter()
            .find(|e| &e.observation.call == call)
            .unwrap()
            .observation
            .response
            .clone()
    });
    let row = EventRow {
        id: "ok".into(),
        as_of: original.as_of,
        facts: original.facts,
        observations,
    };
    let mut gap = row.clone();
    gap.id = "gap".into();
    gap.observations.pop();
    save(root, &[row, gap]);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    check(
        observed_cmd(root, example(), "offline", &listener)
            .output()
            .unwrap(),
        0,
    );
    let results = lines(&fs::read(root.join("offline/decisions.jsonl")).unwrap());
    let decision = direct.result.unwrap();
    assert_eq!(decision["outcome"], "REVIEW");
    assert_eq!(results[0]["candidate"]["decision"], decision);
    assert_eq!(results[1]["status"], "missing");
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
