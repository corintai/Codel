use super::*;
use codel::{backtest::*, err, Result};

fn invoke_jsonl(root: &Path, out: &str, args: &[&str]) -> Value {
    invoke(root, out, &[args, JSONL].concat(), 0)
}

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
    invoke_jsonl(root, out, args);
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
    skipped.observations[0].source = Source::Sample;
    skipped.observations[0].available_at = None;
    save(root, std::slice::from_ref(&skipped));
    assert_eq!(
        invoke(root, "spoof", &["--allow-mock"], 1)["code"],
        "E_DATASET"
    );
    skipped.observations[0].source = Source::Mock;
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
    let policy = condition("{all: [facts.amount > 0, feature.total > 1]}")
        + r#"feature:
  - id: total
    from: payments
    aggregate:
      method: COUNT
      where:
        all:
          - amount == facts.amount
          - 'status in ["paid", "complete"]'
      window: 24h
      available_at: visible
"#;
    let p = write_policy(root, "new", &policy, SCHEMA);
    let plan = EventPlan::new(&p);
    let facts = json!({"amount":10});
    let raw = json!({"timestamp":"at","rows":[
        {"amount":10,"status":"paid","at":"1970-01-01T00:16:39Z","visible":999},
        {"amount":10,"status":"paid","at":"1970-01-01T00:16:39Z","visible":"1970-01-01T00:16:40.800Z"}
    ]});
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
    let make = |guard: &str, asset: &str| {
        condition(r#"{all: ['results.m.status == "COMPLETED"', model.m.score > 5]}"#).replace(
            "  decision:",
            &format!(
                r#"  step:
    - id: m
      model: {asset}
      params: {{amount: "${{facts.amount}}"}}
      when: {guard}
      next: end
  decision:"#
            ),
        )
    };
    let old = write_policy(
        root,
        "old",
        &make("facts.amount not in list.denied", "m"),
        SCHEMA,
    );
    let new = write_policy(root, "new", &make("'true'", "alternate"), SCHEMA);
    let facts = json!({"amount":1});
    let mut plan = EventPlan::new(&new);
    plan.baseline = Some(&old);
    let mut obs = prepare_event_observations(&plan, &facts, 1000, |c, _| {
        let mut e = if c.kind == "list" {
            freeze(0, Ok(json!(false)))
        } else {
            freeze(
                if c.declaration["from"] == "m" { 1 } else { 2 },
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
    // Distinct Catalog assets are different logical calls, even with the same local step ID.
    assert_eq!(first["diff"]["source_substituted"], false);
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
    let old = write_policy(root, "old", &services(&["A", "B"], true), SCHEMA);
    let new = write_policy(root, "new", &services(&["B", "A"], true), SCHEMA);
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
    write_policy(root, "new", &services(&["A", "A"], true), SCHEMA);
    let r = run_events_both(root, "twice", &[snapshots], &[]);
    // Parallel reads consume evidence atomically.
    assert_eq!(r.pairs[0]["candidate"]["observations_used"], json!([]));
    assert_eq!(r.errors[0]["reason"], "unrecorded_call");

    let doc = condition("facts.amount in list.denied");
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

const CONTINUOUS: &[&str] = &[
    "--baseline",
    "old",
    "--mode",
    "continuous",
    "--initial-state",
    "empty",
];
const COUNT_SCHEMA: &str = "name: count\nfields: {user: {type: STRING, required: true}}";
const COUNT: &str = r#"codel: "0.1"
registry: [{when: "true", pipeline: count}]
state: [{id: strikes, from: moderation, key: facts.user, value_type: INTEGER}]
pipeline:
  id: count
  step:
    - {id: add, state: strikes, operation: INCREMENT, value: 1, next: end}
  decision:
    - when: state.strikes.value >= 3
      results: {outcome: DECLINE}
    - default: true
      results: {outcome: REVIEW}
"#;

fn stream() -> Vec<EventRow> {
    ["A", "B", "A", "A"]
        .into_iter()
        .enumerate()
        .map(|(n, user)| event(&format!("event-{n}"), json!({"user":user}), vec![]))
        .collect()
}

#[test]
fn continuous_isolated_histories_match_sdk_and_report_effects() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let old = write_policy(root, "old", COUNT, COUNT_SCHEMA);
    let rows = stream();
    save(root, &rows);
    for (dir, doc, writes) in [
        ("threshold", COUNT.replace(">= 3", ">= 2"), false),
        ("double", COUNT.replace("value: 1", "value: 2"), true),
    ] {
        let candidate = write_policy(root, "new", &doc, COUNT_SCHEMA);
        invoke_jsonl(root, dir, CONTINUOUS);
        let out = root.join(dir);
        let pairs = lines(&fs::read(out.join("decisions.jsonl")).unwrap());
        let mut plan = EventPlan::new(&candidate);
        plan.baseline = Some(&old);
        let mut sdk = vec![];
        let summary = run_continuous(
            plan,
            &InitialState::empty(),
            rows.iter().cloned().map(Ok),
            |r| {
                sdk.push(json!(r));
                Ok(())
            },
            |_| {},
            || false,
        )
        .unwrap();
        assert_eq!(pairs, sdk);
        assert_eq!(summary.summary, read(&out.join("summary.json")));
        assert_eq!(summary.summary["comparable"], 4);
        assert_eq!(summary.summary["changed"], 1);
        assert_eq!(summary.summary["outcome_changed"], 1);
        assert_eq!(pairs[2]["candidate"]["decision"]["outcome"], "DECLINE");
        assert_eq!(pairs[2]["baseline"]["decision"]["outcome"], "REVIEW");
        let manifest = read(&out.join("manifest.json"));
        assert_eq!(manifest["mode"], "continuous");
        assert_eq!(manifest["initial_state"]["kind"], "empty");
        assert_eq!(manifest["evidence_tier"], "continuous_scenario");
        assert_eq!(manifest["history"], "assumed_scenario");
        assert_eq!(manifest["ordering"], "assumed_file_order");
        assert_eq!(summary.summary["denominator"], 4);
        assert_eq!(summary.summary["excluded"], 0);
        for (i, writer) in [None, None, Some(0), Some(2)].iter().enumerate() {
            assert_eq!(pairs[i]["diff"]["writes_changed"], writes);
            for name in ["baseline", "candidate"] {
                assert_eq!(
                    pairs[i][name]["state"],
                    json!({"reads":[{"state":"strikes","writer_index":writer}],"staged":["strikes"],"commit":"committed"})
                );
            }
        }
    }
}

#[test]
fn continuous_missing_or_ambiguous_read_blocks_only_affected_side() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write_policy(root, "old", COUNT, COUNT_SCHEMA);
    let candidate = write_policy(
        root,
        "new",
        &COUNT.replace(
            "  decision:",
            r#"  decision:
    - when:
        all:
          - facts.user == "B"
          - facts.user in list.denied
      results: {outcome: DECLINE}"#,
        ),
        COUNT_SCHEMA,
    );
    let mut rows = stream();
    for dir in ["missing", "ambiguous"] {
        if dir == "ambiguous" {
            let rec = candidate.record(json!({"user":"B"}), 1000, &|c: &Call| {
                Ok(match c.kind.as_str() {
                    "state" => json!({"found":false}),
                    "list" => json!(true),
                    "commit" => json!({"committed":true}),
                    _ => unreachable!(),
                })
            });
            let obs = rec
                .observations
                .into_iter()
                .find(|o| o.call.kind == "list")
                .unwrap();
            rows[1].observations = [false, true]
                .map(|value| EventObservation {
                    source: Source::Historical,
                    source_id: "denied".into(),
                    available_at: Some(500),
                    matching: Matching::Ordered,
                    observation: codel::Observation {
                        call: obs.call.clone(),
                        response: Ok(json!(value)),
                    },
                })
                .to_vec();
        }
        save(root, &rows);
        invoke_jsonl(root, dir, CONTINUOUS);
        let out = root.join(dir);
        let other = format!("{dir}-db");
        invoke(root, &other, CONTINUOUS, 0);
        sqlite::equivalent(&out, &root.join(other));
        let summary = read(&out.join("summary.json"));
        assert_eq!(summary["baseline"]["ok"], 4);
        assert_eq!(summary["candidate"]["blocked"], 2);
        assert_eq!(summary["candidate"]["missing"], 1);
        assert_eq!(summary["candidate"]["ok"], 1);
        assert_eq!(summary["history"], "assumed_scenario");
        assert_eq!(summary["total"], 4);
        assert_eq!(summary["denominator"], 1);
        assert_eq!(summary["excluded"], 3);
        assert_eq!(summary["incomparable"], 3);
        assert_eq!(
            read(&out.join("transitions.json"))["pairs"],
            json!([{"from":"REVIEW","to":"REVIEW","count":1}])
        );
        let errors = lines(&fs::read(out.join("errors.jsonl")).unwrap());
        assert_eq!(errors.len(), 3);
        for diagnostic in &errors[1..] {
            assert_eq!(diagnostic["side"], "candidate");
            assert_eq!(diagnostic["code"], "E_BLOCKED");
            assert_eq!(diagnostic["blocked_by"], "event-1");
        }
        assert_eq!(summary["missing"], 1);
        assert_eq!(summary["blocked"], 2);
        assert_eq!(summary["comparable"], 1);
        let pairs = lines(&fs::read(out.join("decisions.jsonl")).unwrap());
        assert_eq!(pairs[1]["candidate"]["state"]["commit"], "not_attempted");
        assert_eq!(pairs[1]["candidate"]["state"]["staged"], json!(["strikes"]));
        assert_eq!(
            pairs[1]["candidate"]["reason"],
            if dir == "missing" {
                "unrecorded_call"
            } else {
                "ambiguous_observation"
            }
        );
        for i in [2, 3] {
            assert_eq!(pairs[i]["baseline"]["state"]["commit"], "committed");
            assert_eq!(pairs[i]["candidate"]["blocked_by"], "event-1");
            assert_eq!(pairs[i]["candidate"]["status"], "blocked");
            assert_eq!(pairs[i]["candidate"]["state"]["reads"], json!([]));
            assert!(pairs[i].get("diff").is_none());
        }
        assert_eq!(pairs[3]["baseline"]["decision"]["outcome"], "DECLINE");
    }
}

#[test]
fn continuous_snapshot_validation_and_event_order_are_preflighted() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write_policy(root, "old", COUNT, COUNT_SCHEMA);
    let p = write_policy(root, "new", COUNT, COUNT_SCHEMA);
    let mut rows = stream();
    save(root, &rows);
    let entry =
        json!({"provider":"moderation","state":"strikes","key":"A","value":2,"revision":"r0"});
    let args = ["--mode", "continuous", "--initial-state", "snapshot"];
    // Serde ordinarily accepts structs as positional arrays. Reject both levels.
    fs::write(root.join("snapshot"), json!([1, [entry]]).to_string()).unwrap();
    assert_eq!(invoke(root, "bad", &args, 1)["code"], "E_DATASET");
    for entries in [
        json!([["moderation", "strikes", "A", 2, "r0"]]),
        json!([{"provider":"moderation","state":"strikes","key":"A","value":2,"revision":null}]),
        json!([entry, entry]),
        json!([{"provider":"moderation","state":"strikes","key":1,"value":2,"revision":"r0"}]),
        json!([{"provider":"moderation","state":"strikes","key":"A","value":"2","revision":"r0"}]),
    ] {
        fs::write(
            root.join("snapshot"),
            json!({"schema_version":1,"entries":entries}).to_string(),
        )
        .unwrap();
        assert_eq!(invoke(root, "bad", &args, 1)["code"], "E_DATASET");
    }
    fs::write(
        root.join("snapshot"),
        json!({"schema_version":1,"entries":[entry]}).to_string(),
    )
    .unwrap();
    invoke_jsonl(root, "warm", &args);
    let warm = lines(&fs::read(root.join("warm/decisions.jsonl")).unwrap());
    assert_eq!(warm[0]["candidate"]["decision"]["outcome"], "DECLINE");
    assert_eq!(
        read(&root.join("warm/manifest.json"))["history"],
        "assumed_scenario"
    );
    assert_eq!(read(&root.join("warm/summary.json"))["denominator"], 4);
    assert_eq!(
        warm[0]["candidate"]["state"]["reads"][0]["writer_index"],
        Value::Null
    );
    assert_eq!(
        read(&root.join("warm/manifest.json"))["initial_state"]["sha256"],
        digest(&root.join("snapshot"))
    );
    rows[3].as_of = 999;
    save(root, &rows);
    assert_eq!(invoke(root, "bad", CONTINUOUS, 1)["line"], 4);
    rows[3].as_of = 1000;
    rows[3].observations =
        prepare_event_observations(&EventPlan::new(&p), &rows[3].facts, 1000, |call, _| {
            Ok(Some(match call.kind.as_str() {
                "state" => freeze(0, Ok(json!({"found":false}))),
                "commit" => freeze(1, Ok(json!({"committed":true}))),
                _ => unreachable!(),
            }))
        })
        .unwrap();
    save(root, &rows);
    assert_eq!(invoke(root, "bad", CONTINUOUS, 1)["line"], 4);
    save(root, &rows[..3]);
    write_policy(
        root,
        "old",
        &COUNT.replace("from: moderation", "from: other"),
        COUNT_SCHEMA,
    );
    assert_eq!(invoke(root, "bad", CONTINUOUS, 1)["code"], "E_DATASET");
    assert_eq!(
        invoke(
            root,
            "bad",
            &[
                "--mode",
                "continuous",
                "--workers",
                "2",
                "--initial-state",
                "empty"
            ],
            2
        )["code"],
        "E_USAGE"
    );
}

#[test]
fn continuous_confirmed_error_discards_staged_writes_and_peer_still_commits() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let contract = COUNT_SCHEMA.replace(
        "fields: {",
        "fields: {divisor: {type: INTEGER, required: true}, ",
    );
    write_policy(root, "old", COUNT, &contract);
    write_policy(
        root,
        "new",
        &COUNT.replace(
            "when: state.strikes.value >= 3",
            "when: state.strikes.value / facts.divisor >= 3",
        ),
        &contract,
    );
    let mut rows = stream();
    for (i, row) in rows.iter_mut().enumerate() {
        row.facts["divisor"] = json!(if i == 0 { 0 } else { 1 });
    }
    save(root, &rows);
    invoke_jsonl(root, "run", CONTINUOUS);
    let pairs = lines(&fs::read(root.join("run/decisions.jsonl")).unwrap());
    assert_eq!(pairs[0]["candidate"]["code"], "E_DIVISION_BY_ZERO");
    assert_eq!(pairs[0]["candidate"]["state"]["staged"], json!(["strikes"]));
    assert_eq!(pairs[0]["candidate"]["state"]["commit"], "not_attempted");
    assert_eq!(
        pairs[2]["candidate"]["state"]["reads"][0]["writer_index"],
        Value::Null
    );
    assert_eq!(pairs[2]["baseline"]["state"]["reads"][0]["writer_index"], 0);
    assert_eq!(pairs[3]["baseline"]["decision"]["outcome"], "DECLINE");
    assert_eq!(pairs[3]["candidate"]["decision"]["outcome"], "REVIEW");
    save(root, &rows[..3]);
    invoke_jsonl(root, "prefix", CONTINUOUS);
    assert_eq!(
        lines(&fs::read(root.join("prefix/decisions.jsonl")).unwrap()),
        pairs[..3]
    );
}

#[test]
fn independent_records_require_exact_commit_arguments() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let original = write_policy(root, "old", COUNT, COUNT_SCHEMA);
    let mut out = fs::File::create(root.join("input")).unwrap();
    for (index, row) in stream().into_iter().enumerate() {
        let record = original.record(row.facts, row.as_of, &|call: &Call| {
            Ok(match call.kind.as_str() {
                "state" if index < 2 => json!({"found":false}),
                "state" => json!({"found":true,"value":index-1,"revision":index}),
                "commit" => json!({"committed":true}),
                _ => unreachable!(),
            })
        });
        writeln!(out, "{}", envelope(index, &record)).unwrap();
    }
    drop(out);
    for (dir, doc, expected) in [
        ("threshold", COUNT.replace(">= 3", ">= 2"), 4),
        ("double", COUNT.replace("value: 1", "value: 2"), 0),
    ] {
        write_policy(root, "new", &doc, COUNT_SCHEMA);
        invoke_jsonl(root, dir, &["--baseline", "old"]);
        let summary = read(&root.join(dir).join("summary.json"));
        assert_eq!(summary["comparable"], expected);
        assert_eq!(summary["missing"], 4 - expected);
        assert_eq!(
            summary["outcome_changed"],
            if expected == 4 { 1 } else { 0 }
        );
    }
}

#[test]
fn continuous_frozen_catalog_supplies_state_types() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write_policy(
        root,
        "new",
        &COUNT
            .replace("moderation", "risk_counters")
            .replace(", value_type: INTEGER", ""),
        COUNT_SCHEMA,
    );
    save(root, &stream());
    let catalog = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/config/risk/resources.yaml"
    );
    let args = [
        "--mode",
        "continuous",
        "--initial-state",
        "empty",
        "--resources",
        catalog,
    ];
    invoke_jsonl(root, "result", &args);
    assert_eq!(
        read(&root.join("result/manifest.json"))["candidate"]["catalog_revision"],
        codel::ResourceConfig::from_file(Path::new(catalog))
            .unwrap()
            .catalog()
            .revision()
    );
    let rows = lines(&fs::read(root.join("result/decisions.jsonl")).unwrap());
    assert_eq!(rows[3]["candidate"]["decision"]["outcome"], "DECLINE");
}

fn list_projection(policy: &Policy, mode: &str, root: &Path) -> (Policy, codel::Runtime) {
    let document = json!({"provider":[{
        "id":"local","type":"memory","entries":["staff"],"lists":{"denied":{
            "description":"Denied","key":{"type":"STRING","description":"Name"},"match_type":mode
        }}
    }]});
    let resources = codel::ResourceConfig::from_value(&document).unwrap();
    let catalog = resources.catalog();
    fs::write(root.join(mode), document.to_string()).unwrap();
    (
        policy.with_catalog(&catalog).unwrap(),
        codel::Runtime::from_resources(resources, root).unwrap(),
    )
}

#[test]
fn runtime_preparation_preserves_distinct_list_modes_and_checks_keys() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let raw = write_policy(
        root,
        "new",
        &condition("facts.name in list.denied"),
        "name: example\nfields: {name: {type: STRING, required: true}}",
    );
    let (_, prefix) = list_projection(&raw, "PREFIX", root);
    let (_, exact) = list_projection(&raw, "EXACT", root);
    let base = raw.with_runtime(&prefix).unwrap();
    let next = raw.with_runtime(&exact).unwrap();
    let mut plan = EventPlan::new(&next);
    plan.baseline = Some(&base);
    let facts = json!({"name":"staff/one"});
    let items = prepare_event_observations(&plan, &facts, 1000, |call, _| {
        let prefix = call.declaration["match_type"] == "PREFIX";
        Ok(Some(freeze(usize::from(!prefix), Ok(json!(prefix)))))
    })
    .unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(
        items[0].observation.call.declaration["match_type"],
        "PREFIX"
    );
    assert_eq!(items[1].observation.call.declaration["match_type"], "EXACT");
    let mut bad = items[0].clone();
    bad.observation.call.args = json!(42);
    let row = event("bad", facts.clone(), vec![bad.clone()]);
    assert_eq!(row.validate(&plan).unwrap_err().code, "E_DATASET");
    let bad = Supplement {
        source: bad.source,
        source_id: bad.source_id,
        available_at: bad.available_at,
        observation: bad.observation,
    };
    assert_eq!(
        bad.validate(&base, 1000, false).unwrap_err().code,
        "E_DATASET"
    );
    let mut wrong_exact = bad.clone();
    wrong_exact.observation.call.declaration["match_type"] = json!("EXACT");
    assert_eq!(
        wrong_exact.validate(&next, 1000, false).unwrap_err().code,
        "E_DATASET"
    );
    let r = base.record_runtime(facts, 1000, &prefix).record;
    let pair = Plan {
        baseline: &base,
        candidate: &next,
    };
    let extra = prepare_supplement(pair, &r, false, |call| {
        assert_eq!(call.declaration["match_type"], "EXACT");
        Ok(Some(freeze(0, Ok(json!(false))).reply))
    })
    .unwrap();
    assert_eq!(extra[0].observation.call.declaration["match_type"], "EXACT");
    run_supplemented(
        pair,
        SupplementOptions::default(),
        [Ok(SupplementedRow {
            row: Row {
                id: "one".into(),
                record: r,
            },
            observations: extra,
        })],
        |pair| {
            assert!(pair.diff.as_ref().unwrap().outcome_changed);
            assert_eq!(
                pair.candidate.evidence.as_ref().unwrap().supplement_used,
                vec![0]
            );
            Ok(())
        },
        |_| {},
        || false,
    )
    .unwrap();
}

#[test]
fn runtime_and_catalog_apply_the_same_model_and_state_types() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let state = condition("state.attempts.found")
        + "state: [{id: attempts, from: counters, key: facts.amount}]\n";
    let model = SIMPLE.replace(
        "  decision:",
        "  step: [{id: m, model: risk, params: {a: 1}, next: end}]\n  decision:",
    );
    let facts = json!({"amount":1});
    for (kind, doc, provider, good, bad) in [
        (
            "state",
            state,
            json!({"id":"count","type":"sql","driver":"sqlite","path":"counts.sqlite",
            "state_stores":{"counters":{"description":"Counts","key_types":["INTEGER"],"value_types":["INTEGER"]}}}),
            json!({"found":true,"value":1,"revision":"a"}),
            json!({"found":true,"value":"bad","revision":"a"}),
        ),
        (
            "model",
            model,
            json!({"id":"predictor","type":"http","url":"https://example.invalid","models":{
                "risk":{"path":"/predict","description":"Score","inputs":{"a":{"type":"INTEGER","description":"A"}},"outputs":{"score":{"type":"INTEGER","description":"Score"}}}
            }}),
            json!({"score":2}),
            json!({"score":false}),
        ),
    ] {
        let raw = write_policy(root, kind, &doc, SCHEMA);
        let resources = codel::ResourceConfig::from_value(&json!({"provider":[provider]})).unwrap();
        let catalog = raw.with_catalog(&resources.catalog()).unwrap();
        let runtime = codel::Runtime::from_resources(resources, root).unwrap();
        let runtime = raw.with_runtime(&runtime).unwrap();
        for p in [&runtime, &catalog] {
            let plan = EventPlan::new(p);
            let mut entries = prepare_event_observations(&plan, &facts, 1000, |call, _| {
                assert_eq!(call.kind, kind);
                assert_eq!(
                    if kind == "state" {
                        &call.declaration["value_type"]
                    } else {
                        &call.declaration["fields"]["score"]
                    },
                    "INTEGER"
                );
                Ok(Some(freeze(0, Ok(good.clone()))))
            })
            .unwrap();
            entries[0].observation.response = Ok(bad.clone());
            let row = event("invalid", facts.clone(), entries);
            assert_eq!(row.validate(&plan).unwrap_err().code, "E_DATASET");
            if kind == "state" {
                InitialState::empty().validate(&plan).unwrap();
                let snapshot = |v: Value| {
                    InitialState::from_json(&serde_json::to_vec(&json!({"schema_version":1,
                    "entries":[{"provider":"counters","state":"attempts","key":1,"value":v,"revision":"r0"}]})).unwrap()).unwrap()
                };
                let seed = snapshot(json!(1));
                assert_eq!(
                    snapshot(json!("bad")).validate(&plan).unwrap_err().code,
                    "E_DATASET"
                );
                run_continuous(
                    plan,
                    &seed,
                    [Ok(event("one", facts.clone(), vec![]))],
                    |row| {
                        assert_eq!(
                            row.candidate.result.decision.as_ref().unwrap()["outcome"],
                            "DECLINE"
                        );
                        Ok(())
                    },
                    |_| {},
                    || false,
                )
                .unwrap();
            }
        }
    }
}

#[test]
fn ambiguous_projections_fail_in_event_and_supplement_preflight() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let raw = write_policy(
        root,
        "new",
        &condition("facts.name in list.denied"),
        "name: example\nfields: {name: {type: STRING, required: true}}",
    );
    let (base, prefix_runtime) = list_projection(&raw, "PREFIX", root);
    let (next, exact_runtime) = list_projection(&raw, "EXACT", root);
    let facts = json!({"name":"staff/one"});
    let untagged = prepare_event_observations(&EventPlan::new(&raw), &facts, 1000, |_, _| {
        Ok(Some(freeze(0, Ok(json!(true)))))
    })
    .unwrap();
    let bare = event("case", facts.clone(), untagged);
    let mut events = EventPlan::new(&next);
    events.baseline = Some(&base);
    assert_eq!(bare.validate(&events).unwrap_err().code, "E_DATASET");
    let cli_args = [
        "--baseline",
        "new",
        "--baseline-resources",
        "PREFIX",
        "--resources",
        "EXACT",
    ];
    save(root, std::slice::from_ref(&bare));
    assert_eq!(invoke(root, "bad-event", &cli_args, 1)["code"], "E_DATASET");

    let projected = prepare_event_observations(&events, &facts, 1000, |call, _| {
        let prefix = call.declaration["match_type"] == "PREFIX";
        Ok(Some(freeze(usize::from(!prefix), Ok(json!(prefix)))))
    })
    .unwrap();
    assert_eq!(projected.len(), 2);
    // A pair of runtime recordings of the same logical resource must
    // preserve the respective match modes in a single Event.
    let mut live = projected.clone();
    for (entry, rt) in live.iter_mut().zip([&prefix_runtime, &exact_runtime]) {
        let saved = raw.record_runtime(facts.clone(), 1000, rt);
        let observation = saved.record.observations.into_iter().next().unwrap();
        assert_eq!(observation, entry.observation);
        entry.observation = observation;
    }
    let both = event("both", facts.clone(), live);
    save(root, &[both]);
    invoke_jsonl(root, "both", &cli_args);
    let pair = read(&root.join("both/decisions.jsonl"));
    assert_eq!(pair["baseline"]["observations_used"], json!([0]));
    assert_eq!(pair["candidate"]["observations_used"], json!([1]));

    let plan = Plan {
        baseline: &base,
        candidate: &next,
    };
    let record = base.record(facts.clone(), 1000, &|_: &Call| Ok(json!(true)));
    let mut extra = prepare_supplement(plan, &record, false, |call| {
        assert_eq!(call.declaration["match_type"], "EXACT");
        Ok(Some(freeze(1, Ok(json!(false))).reply))
    })
    .unwrap();
    assert_eq!(extra.len(), 1);
    dataset(root, &record, 1);
    let save_extra = |entries: &[Supplement]| {
        fs::write(
            root.join("extra"),
            json!({
                "schema_version":1,"kind":"supplement","id":"tx-0","observations":entries
            })
            .to_string(),
        )
        .unwrap()
    };
    let args = [cli_args.as_slice(), &["--supplement", "extra"]].concat();
    save_extra(&extra);
    invoke_jsonl(root, "supplement", &args);
    let pair = read(&root.join("supplement/decisions.jsonl"));
    assert_eq!(pair["candidate"]["decision"]["outcome"], "APPROVE");
    extra[0].observation.call = bare.observations[0].observation.call.clone();
    save_extra(&extra);
    assert_eq!(
        invoke(root, "bad-supplement", &args, 1)["code"],
        "E_DATASET"
    );
    assert_eq!(
        run_supplemented(
            plan,
            Default::default(),
            [Ok(SupplementedRow {
                row: Row {
                    id: "case".into(),
                    record
                },
                observations: extra
            })],
            |_| panic!("invalid evidence must not be published"),
            |_| {},
            || false
        )
        .err()
        .unwrap()
        .code,
        "E_DATASET"
    );

    for (a, b) in [(&raw, &next), (&next, &raw), (&next, &next)] {
        let mut compatible = EventPlan::new(b);
        compatible.baseline = Some(a);
        let merged = prepare_event_observations(&compatible, &facts, 1000, |_, _| {
            Ok(Some(freeze(0, Ok(json!(false)))))
        })
        .unwrap();
        assert_eq!(merged.len(), 1);
        run_events(
            compatible,
            [Ok(bare.clone()), Ok(event("merged", facts.clone(), merged))],
            |row| {
                assert_eq!(row.baseline.as_ref().unwrap().result.observations_used, [0]);
                assert_eq!(row.candidate.result.observations_used, [0]);
                Ok(())
            },
            |_| {},
            || false,
        )
        .unwrap();
    }
}

#[test]
fn conflicting_model_and_state_projections_require_explicit_declarations() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let facts = json!({"amount":1});
    let model = SIMPLE.replace(
        "  decision:",
        r#"  step: [{id: m, model: risk, params: {a: 1}, next: end}]
  decision:"#,
    );
    let state = condition("state.attempts.found")
        + "state: [{id: attempts, from: counters, key: facts.amount}]\n";
    for (kind, doc, response) in [
        ("model", model, json!({"score":1})),
        ("state", state, json!({"found":false})),
    ] {
        let raw = write_policy(root, kind, &doc, SCHEMA);
        let bind = |ty: &str| {
            let provider = if kind == "model" {
                json!({"id":"predictor","type":"http","url":"https://example.invalid","models":{
                    "risk":{"path":"/predict","description":"Score","inputs":{"a":{"type":"INTEGER","description":"A"}},"outputs":{"score":{"type":ty,"description":"Score"}}}
                }})
            } else {
                json!({"id":"count","type":"sql","driver":"sqlite","path":"counts.sqlite",
                    "state_stores":{"counters":{"description":"Counts","key_types":["INTEGER"],"value_types":[ty]}}
                })
            };
            let c = codel::ResourceConfig::from_value(&json!({"provider":[provider]}))
                .unwrap()
                .catalog();
            raw.with_catalog(&c).unwrap()
        };
        let base = bind("INTEGER");
        let next = bind(if kind == "model" { "NUMBER" } else { "STRING" });
        let untagged = prepare_event_observations(&EventPlan::new(&raw), &facts, 1000, |_, _| {
            Ok(Some(freeze(0, Ok(response.clone()))))
        })
        .unwrap();
        assert_eq!(untagged.len(), 1);
        let mut plan = EventPlan::new(&next);
        plan.baseline = Some(&base);
        let row = event("case", facts.clone(), untagged);
        assert_eq!(row.validate(&plan).unwrap_err().code, "E_DATASET", "{kind}");
        if kind == "model" {
            let supplement = Supplement {
                source: Source::Historical,
                source_id: "archive".into(),
                available_at: Some(999),
                observation: row.observations[0].observation.clone(),
            };
            assert_eq!(
                supplement
                    .validate_for_plan(
                        Plan {
                            baseline: &base,
                            candidate: &next
                        },
                        1000,
                        false
                    )
                    .unwrap_err()
                    .code,
                "E_DATASET"
            );
        }
    }
}

fn reuse(root: &Path, out: &str, flags: &[&str], status: i32) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_codel"))
        .current_dir(root)
        .args([
            "backtest",
            "--policy",
            "new",
            "--baseline-run",
            "saved",
            "--output",
            out,
            "--progress",
            "jsonl",
        ])
        .args(flags)
        .output()
        .unwrap();
    if status != 0 {
        assert!(!root.join(out).exists());
        let events = lines(&output.stderr);
        if events.last().is_some_and(|e| e["code"] == "E_DATASET") {
            assert!(events.iter().all(|e| e["phase"] != "publish"));
        }
    }
    check(output, status)
}

#[test]
fn saved_jsonl_rejects_corruption_before_evaluating_any_row() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write_policy(root, "new", SIMPLE, SCHEMA);
    save(root, &[event("one", json!({"amount":1}), vec![])]);
    invoke_jsonl(root, "saved", &["--save-baseline"]);
    let file = root.join("saved/decisions.jsonl");
    let original = fs::read_to_string(&file).unwrap();
    assert!(original.contains("APPROVE"));
    for damaged in [
        original.replace("APPROVE", "DECLINE"),
        original[..10].to_owned(),
        format!("{original}\n"),
        original.repeat(2),
    ] {
        fs::write(&file, damaged).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_codel"))
            .current_dir(root)
            .args([
                "backtest",
                "-p",
                "new",
                "--baseline-run",
                "saved",
                "--output",
                "bad",
                "--progress",
                "jsonl",
            ])
            .output()
            .unwrap();
        let events = lines(&out.stderr);
        assert!(events
            .iter()
            .all(|e| e["phase"] != "evaluate" && e["phase"] != "publish"));
        let error = check(out, 1);
        assert_eq!(error["code"], "E_DATASET");
        assert_eq!(error["stage"], "validate");
        assert!(!root.join("bad").exists());
    }
    fs::write(&file, original).unwrap();
    let path = root.join("saved/manifest.json");
    let mut manifest = read(&path);
    manifest["decisions_sha256"] = json!("0".repeat(64));
    fs::write(path, manifest.to_string()).unwrap();
    assert_eq!(reuse(root, "bad", &[], 1)["code"], "E_DATASET");
}

#[test]
fn saved_policy_paths_are_inherited_and_independently_overridable() {
    for format in ["jsonl", "sqlite"] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dir = root.join("new");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("custom.yaml"), SIMPLE).unwrap();
        fs::write(dir.join("fields.yaml"), SCHEMA).unwrap();
        save(root, &[event("test", json!({"amount":2}), vec![])]);
        invoke(
            root,
            "saved",
            &[
                "--save-baseline",
                "--entry",
                "custom.yaml",
                "--input",
                "fields.yaml",
                "--output-format",
                format,
            ],
            0,
        );
        fs::write(
            dir.join("custom.yaml"),
            SIMPLE.replace("APPROVE", "DECLINE"),
        )
        .unwrap();
        reuse(root, "custom", JSONL, 0);
        assert_eq!(read(&root.join("custom/summary.json"))["changed"], 1);
        write_policy(root, "new", SIMPLE, SCHEMA);
        for (out, flags, entry, input) in [
            ("both", &[][..], "custom.yaml", "fields.yaml"),
            (
                "entry",
                &["--entry", "registry.yaml"][..],
                "registry.yaml",
                "fields.yaml",
            ),
            (
                "input-only",
                &["--input", "input-schema.yaml"][..],
                "custom.yaml",
                "input-schema.yaml",
            ),
        ] {
            reuse(root, out, &[flags, JSONL].concat(), 0);
            let m = read(&root.join(out).join("manifest.json"));
            assert_eq!(m["baseline"]["entry"], "custom.yaml");
            assert_eq!(m["baseline"]["input"], "fields.yaml");
            assert_eq!(m["candidate"]["entry"], entry);
            assert_eq!(m["candidate"]["input"], input);
            assert_eq!(
                read(&root.join(out).join("summary.json"))["changed"],
                usize::from(entry == "custom.yaml")
            );
        }
    }
}

#[test]
fn saved_event_run_replays_imports_after_in_place_edits_and_checks_every_sample() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let risk = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/policies/risk");
    copy(&risk, &root.join("new"));
    fs::write(root.join("new/resources.yaml"), "not part of the archive").unwrap();
    let rows = [24, 12].map(|term| {
        event(
            &format!("q{term}"),
            json!({"operation":"credit.rate","grade":"B","term_months":term,"extra":true}),
            vec![],
        )
    });
    save(root, &rows);
    let receipt = invoke_jsonl(root, "saved", &["--save-baseline", "--project-facts"]);
    let saved = root.join("saved");
    let manifest = read(&saved.join("manifest.json"));
    assert_eq!(
        manifest["dataset_sha256"],
        digest(&saved.join("inputs/events.jsonl"))
    );
    assert_eq!(
        manifest["saved_baseline"]["policy_sha256"],
        digest(&saved.join("inputs/policy.json"))
    );
    assert!(!fs::read_to_string(saved.join("inputs/policy.json"))
        .unwrap()
        .contains("not part of the archive"));
    fs::remove_file(root.join("input")).unwrap();
    let path = root.join("new/rules/term-premium.yaml");
    fs::write(
        &path,
        fs::read_to_string(&path).unwrap().replace("+ 100", "+ 125"),
    )
    .unwrap();
    reuse(root, "comparison", JSONL, 0);
    let out = root.join("comparison");
    let m = read(&out.join("manifest.json"));
    assert_eq!(m["baseline_run"]["run_id"], receipt["run_id"]);
    assert_eq!(
        m["baseline_run"]["manifest_sha256"],
        digest(&saved.join("manifest.json"))
    );
    assert_eq!(m["baseline"], manifest["candidate"]);
    assert_ne!(m["candidate"]["revision"], m["baseline"]["revision"]);
    assert_eq!(m["dataset_sha256"], manifest["dataset_sha256"]);
    assert_eq!(m["input_mode"], "project");
    assert_eq!(fs::read_dir(&out).unwrap().count(), 6);
    let old = lines(&fs::read(saved.join("decisions.jsonl")).unwrap());
    let pairs = lines(&fs::read(out.join("decisions.jsonl")).unwrap());
    for (i, row) in pairs.iter().enumerate() {
        assert_eq!(row["id"], old[i]["id"]);
        assert_eq!(row["baseline"], old[i]["candidate"]);
    }
    assert_eq!(pairs[0]["baseline"]["decision"]["set"]["rate_bps"], 650);
    assert_eq!(pairs[0]["candidate"]["decision"]["set"]["rate_bps"], 675);
    let s = read(&out.join("summary.json"));
    assert_eq!(s["denominator"], 2);
    assert_eq!(s["excluded"], 0);
    assert_eq!(s["changed"], 1);
    assert_eq!(s["outcome_changed"], 0);
    assert_eq!(s["fields_changed"], json!({"set":1}));
    assert_eq!(s["output_fields_changed"], json!({"rate_bps":1}));
    for arg in [
        ["--dataset", "input"],
        ["--mode", "continuous"],
        ["--baseline", "new"],
    ] {
        assert_eq!(reuse(root, "bad", &arg, 2)["code"], "E_USAGE");
    }
    for name in [
        "inputs/events.jsonl",
        "inputs/policy.json",
        "summary.json",
        "decisions.jsonl",
    ] {
        let path = saved.join(name);
        let before = fs::read(&path).unwrap();
        let mut altered = before.clone();
        altered.insert(0, b' ');
        fs::write(&path, altered).unwrap();
        assert_eq!(reuse(root, "bad", &[], 1)["code"], "E_DATASET");
        fs::write(path, before).unwrap();
    }
    let path = saved.join("decisions.jsonl");
    let mut tampered = old;
    tampered[1]["candidate"]["decision"]["outcome"] = json!("DECLINE");
    fs::write(&path, format!("{}\n{}\n", tampered[0], tampered[1])).unwrap();
    let mut forged = manifest;
    forged["files"]["decisions.jsonl"] = json!(digest(&path));
    fs::write(saved.join("manifest.json"), forged.to_string()).unwrap();
    let error = reuse(root, "bad", &[], 1);
    assert_eq!(error["code"], "E_REPLAY");
    assert_eq!(error["line"], 2);
}

#[test]
fn saved_continuous_run_pins_catalog_and_initial_state() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let doc = COUNT
        .replace("moderation", "risk_counters")
        .replace(", value_type: INTEGER", "");
    write_policy(root, "new", &doc, COUNT_SCHEMA);
    save(root, &stream());
    let snapshot = json!({"schema_version":1,"entries":[{"provider":"risk_counters","state":"strikes","key":"A","value":1,"revision":"r0"}]});
    fs::write(root.join("start"), snapshot.to_string()).unwrap();
    let catalog = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/config/risk/resources.yaml"
    );
    invoke(
        root,
        "saved",
        &[
            "--save-baseline",
            "--mode",
            "continuous",
            "--initial-state",
            "start",
            "--resources",
            catalog,
        ],
        0,
    );
    fs::remove_file(root.join("start")).unwrap();
    write_policy(
        root,
        "new",
        &doc.replace("value: 1", "value: 2"),
        COUNT_SCHEMA,
    );
    reuse(root, "comparison", JSONL, 0);
    let rows = lines(&fs::read(root.join("comparison/decisions.jsonl")).unwrap());
    assert_eq!(rows[0]["baseline"]["decision"]["outcome"], "REVIEW");
    assert_eq!(rows[0]["candidate"]["decision"]["outcome"], "DECLINE");
    let summary = read(&root.join("comparison/summary.json"));
    assert_eq!(summary["history"], "assumed_scenario");
    assert_eq!(summary["writes_changed"], 4);
    assert_eq!(summary["changed"], 1);
    fs::write(
        root.join("saved/inputs/initial.json"),
        r#"{"schema_version":1,"entries":[]}"#,
    )
    .unwrap();
    assert_eq!(reuse(root, "bad", &[], 1)["code"], "E_DATASET");
}

#[test]
fn saved_run_preserves_errors_and_excludes_pairs_without_evidence() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write_policy(root, "new", SIMPLE, SCHEMA);
    save(
        root,
        &[
            event("valid", json!({"amount":1}), vec![]),
            event("invalid", json!({}), vec![]),
        ],
    );
    invoke_jsonl(root, "saved", &["--save-baseline"]);
    let single = read(&root.join("saved/summary.json"));
    assert_eq!(single["denominator"], 1);
    assert_eq!(single["excluded"], 1);
    assert!(single["changed"].is_null());
    write_policy(
        root,
        "new",
        &condition("facts.amount in list.denied"),
        SCHEMA,
    );
    reuse(root, "comparison", JSONL, 0);
    let s = read(&root.join("comparison/summary.json"));
    assert_eq!(s["excluded"], 2);
    assert_eq!(s["missing"], 1);
    assert_eq!(s["error"], 1);
    for key in ["denominator", "comparable", "changed", "unchanged"] {
        assert_eq!(s[key], 0);
    }
    let pairs = lines(&fs::read(root.join("comparison/decisions.jsonl")).unwrap());
    assert_eq!(pairs[0]["candidate"]["status"], "missing");
    assert_eq!(pairs[1]["baseline"]["code"], "E_INPUT_SCHEMA");
    assert!(pairs.iter().all(|p| p["diff"].is_null()));
}

#[test]
fn guarded_router_counts_only_evaluated_branches() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let doc = SIMPLE.replace(
        "  decision:",
        r#"  step:
    - id: branch
      when: facts.amount > 0
      route:
        - {when: facts.amount > 1, next: end}
        - {default: true, next: end}
  decision:"#,
    );
    write_policy(root, "new", &doc, SCHEMA);
    let rows = [0, 1, 2].map(|n| event(&n.to_string(), json!({"amount":n}), vec![]));
    let r = run_events_both(root, "report", &rows, &[]);
    let routes = &r.coverage["candidate"]["routes"]["requests"];
    assert_eq!(routes["route/check/branch/default"], 1);
    assert_eq!(routes["route/check/branch/0"], 1);
    let path = r.pairs[0]["candidate"]["path"].as_array().unwrap();
    assert!(path.contains(&json!("skipped/step/check/branch")));
    assert!(!path.contains(&json!("route/check/branch/default")));
}

#[test]
fn sqlite_saved_baselines_roundtrip_both_formats_and_reject_forged_results() {
    for save_sql in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_policy(root, "new", SIMPLE, SCHEMA);
        save(
            root,
            &[
                event("good", json!({"amount":42}), vec![]),
                event("bad", json!({}), vec![]),
            ],
        );
        let (sql, lines) = if save_sql {
            ("saved", "other")
        } else {
            ("other", "saved")
        };
        invoke_jsonl(root, lines, &["--save-baseline"]);
        invoke(root, sql, &["--save-baseline"], 0);
        sqlite::equivalent(&root.join(lines), &root.join(sql));
        let path = root.join("saved/manifest.json");
        let m = read(&path);
        for field in ["output_format", "decisions_sha256"] {
            let mut incomplete = m.clone();
            incomplete.as_object_mut().unwrap().remove(field);
            fs::write(&path, incomplete.to_string()).unwrap();
            assert_eq!(reuse(root, "bad", &[], 1)["code"], "E_DATASET");
        }
        fs::write(&path, m.to_string()).unwrap();
        fs::remove_file(root.join("input")).unwrap();
        write_policy(root, "new", &condition("facts.amount > 10"), SCHEMA);
        reuse(root, "db", &[], 0);
        reuse(root, "json", JSONL, 0);
        sqlite::equivalent(&root.join("json"), &root.join("db"));
        assert_eq!(
            read(&root.join("db/manifest.json"))["baseline_run"]["run_id"],
            m["run_id"]
        );
        if !save_sql {
            continue;
        }
        let db = root.join("saved/results.sqlite");
        let original = fs::read(&db).unwrap();
        let mut bad = m.clone();
        bad["sqlite_schema_version"] = json!(99);
        fs::write(&path, bad.to_string()).unwrap();
        assert_eq!(reuse(root, "bad", &[], 1)["code"], "E_DATASET");
        fs::write(&path, m.to_string()).unwrap();
        for (stmt,code) in [
            ("UPDATE payloads SET body=json_set(body,'$.set','fake') WHERE payload_id=(SELECT decision_id FROM side_results WHERE sample_index=0)","E_REPLAY"),
            ("DELETE FROM side_results WHERE sample_index=0","E_DATASET"),
            ("UPDATE samples SET as_of=999 WHERE sample_index=0","E_REPLAY"),
        ]{
            fs::write(&db,&original).unwrap();
            fs::write(&path,m.to_string()).unwrap();
            let conn=rusqlite::Connection::open(&db).unwrap();
            conn.execute_batch(stmt).unwrap();
            drop(conn);
            assert_eq!(reuse(root,"bad",&[],1)["code"],"E_DATASET");
            let mut forged=m.clone();
            forged["files"]["results.sqlite"]=json!(digest(&db));
            fs::write(&path,forged.to_string()).unwrap();
            let error=reuse(root,"bad",&[],1);
            assert_eq!(error["code"],code);
            if code=="E_REPLAY" {assert_eq!(error["line"],1);}
        }
    }
}

#[test]
fn sqlite_continuous_baseline_preserves_file_order_with_equal_clocks() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write_policy(root, "new", COUNT, COUNT_SCHEMA);
    save(root, &stream());
    invoke(
        root,
        "saved",
        &[
            "--mode",
            "continuous",
            "--initial-state",
            "empty",
            "--save-baseline",
            "--output-format",
            "sqlite",
        ],
        0,
    );
    write_policy(
        root,
        "new",
        &COUNT.replace("value: 1", "value: 2"),
        COUNT_SCHEMA,
    );
    reuse(root, "db", &[], 0);
    reuse(root, "json", JSONL, 0);
    sqlite::equivalent(&root.join("json"), &root.join("db"));
    assert_eq!(read(&root.join("json/summary.json"))["writes_changed"], 4);
}

#[test]
fn prepare_one_list_position_in_both_binding_orders() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let raw = write_policy(
        root,
        "new",
        &condition("facts.name in list.denied"),
        "name: example\nfields: {name: {type: STRING, required: true}}",
    );
    let (catalog, runtime) = list_projection(&raw, "PREFIX", root);
    let bound = raw.with_runtime(&runtime).unwrap();
    let facts = json!({"name":"staff/one"});
    for (a, b) in [
        (&raw, &bound),
        (&bound, &raw),
        (&catalog, &bound),
        (&bound, &catalog),
    ] {
        let mut plan = EventPlan::new(b);
        plan.baseline = Some(a);
        let items = prepare_event_observations(&plan, &facts, 1000, |_, _| {
            Ok(Some(freeze(0, Ok(json!(true)))))
        })
        .unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0].observation.call.declaration["match_type"],
            "PREFIX"
        );
        run_events(
            plan,
            [Ok(event("both", facts.clone(), items))],
            |r| {
                assert!(!r.diff.as_ref().unwrap().decision.changed);
                Ok(())
            },
            |_| {},
            || false,
        )
        .unwrap();
    }
}

#[test]
fn supplements_classify_effective_list_contracts_even_when_baseline_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let schema = "name: example\nfields: {name: {type: STRING, required: true}}";
    let old = write_policy(
        root,
        "old",
        &condition("false && (facts.name in list.denied)"),
        schema,
    );
    let raw = write_policy(root, "new", &condition("facts.name in list.denied"), schema);
    let (old_catalog, prefix) = list_projection(&old, "PREFIX", root);
    let (_, exact) = list_projection(&raw, "EXACT", root);
    let old_rt = old.with_runtime(&prefix).unwrap();
    let facts = json!({"name":"staff/one"});
    for baseline in [&old_rt, &old_catalog] {
        let record = baseline.record(facts.clone(), 1000, &Unbound);
        assert!(record.observations.is_empty());
        for (rt, expected) in [(&exact, "substitution"), (&prefix, "newly_reached")] {
            let candidate = raw.with_runtime(rt).unwrap();
            let plan = Plan {
                baseline,
                candidate: &candidate,
            };
            let observations = prepare_supplement(plan, &record, false, |_| {
                Ok(Some(freeze(0, Ok(json!(false))).reply))
            })
            .unwrap();
            run_supplemented(
                plan,
                SupplementOptions::default(),
                [Ok(SupplementedRow {
                    row: Row {
                        id: "one".into(),
                        record: record.clone(),
                    },
                    observations,
                })],
                |r| {
                    let ev = r.candidate.evidence.as_ref().unwrap();
                    assert_eq!(ev.evidence_used[0].classification, Some(expected));
                    assert_eq!(ev.source_substituted, expected == "substitution");
                    Ok(())
                },
                |_| {},
                || false,
            )
            .unwrap();
        }
    }
}

#[path = "wide.rs"]
mod wide;
