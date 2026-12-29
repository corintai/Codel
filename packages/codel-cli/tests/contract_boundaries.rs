//! Exercise the real byte-oriented adapters and the live/offline boundary.
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

fn cli(root: &Path, args: &[&str], success: bool) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_codel"))
        .current_dir(root)
        .args(args)
        .arg("--no-daemon")
        .output()
        .unwrap();
    assert_eq!(out.status.success(), success, "{args:?}: {out:?}");
    serde_json::from_slice(if out.stdout.is_empty() {
        &out.stderr
    } else {
        &out.stdout
    })
    .unwrap_or_else(|e| panic!("{args:?}: {out:?} {e}"))
}
fn read(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn invalid_first_parameter_stops_live_and_offline_before_other_reads() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = root.join("prices.db");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(
            "CREATE TABLE products(id INTEGER,cost INTEGER); INSERT INTO products VALUES (5,25);",
        )
        .unwrap();
    fs::write(
        root.join("bindings.yaml"),
        format!(
            r#"provider:
  - id: web
    type: http
    url: http://127.0.0.1:1
    services:
      store:
        description: Test
        operations:
          read:
            method: GET
            path: /credit/{{a}}
            query_params: [z]
            description: Test
            params:
              a: {{type: INTEGER, description: Test}}
              z: {{type: NUMBER, description: Test}}
            response:
              monthly: {{type: INTEGER, description: Test}}
  - id: prices
    type: sql
    driver: sqlite
    url: sqlite://{}
    default_schema: main
    feature_sources:
      products:
        fields: {{id: INTEGER, cost: INTEGER}}
        lookup: {{keys: [id]}}
"#,
            db.display()
        ),
    )
    .unwrap();
    fs::write(root.join("input-schema.yaml"), "name: test\nfields: {}").unwrap();
    fs::write(root.join("request.json"), "{}").unwrap();
    fs::write(
        root.join("fixtures.json"),
        r#"{"as_of":100,"responses":{},"calls":[]}"#,
    )
    .unwrap();
    cli(
        root,
        &[
            "catalog",
            "refresh",
            "--bindings",
            "bindings.yaml",
            "--home",
            root.to_str().unwrap(),
        ],
        true,
    );
    for (i, expr) in ["1 / 0", "feature.cost"].iter().enumerate() {
        fs::write(
            root.join("registry.yaml"),
            r#"codel: "0.1"
registry: [{when: "true", pipeline: main}]
feature: [{id: cost, from: products, lookup: {where: 'id == 5'}}]
pipeline:
  id: main
  step:
    - {id: check, service: store.read, params: {z: "${NEXT}", a: "${round(null)}"}, next: end}
  decision: [{default: true, results: {outcome: PASS}}]
"#
            .replace("NEXT", expr),
        )
        .unwrap();
        let file = format!("{i}.json");
        let live = cli(
            root,
            &["explain", "--bindings", "bindings.yaml", "--record", &file],
            false,
        );
        assert_eq!(live["code"], "E_BINDING");
        assert_eq!(read(&root.join(&file))["observations"], json!([]));
        let offline = cli(
            root,
            &[
                "execute",
                "--offline",
                "--catalog",
                "catalog.json",
                "--fixture",
                "fixtures.json",
            ],
            false,
        );
        assert_eq!(live, offline);
        let replay = cli(
            root,
            &[
                "replay",
                "--offline",
                "--record",
                &file,
                "--catalog",
                "catalog.json",
            ],
            false,
        );
        assert_eq!(replay, live);
    }
}

#[test]
fn lookup_index_diagnostic_survives_lowering() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("input-schema.yaml"),
        "name: test\nfields: {ids: {type: ARRAY, items: INTEGER, required: true}}",
    )
    .unwrap();
    for (expr, path) in [
        ("id == facts.ids[0]", ""),
        ("{all: ['tenant == 1', 'id == facts.ids[0]']}", "/all/1"),
    ] {
        fs::write(
            root.join("registry.yaml"),
            r#"codel: "0.1"
registry: [{when: "true", pipeline: p}]
feature: [{id: f, from: profiles, lookup: {where: EXPR}}]
pipeline: {id: p, decision: [{default: true, results: {outcome: PASS}}]}
"#
            .replace(
                "EXPR",
                if path.is_empty() {
                    "'id == facts.ids[0]'"
                } else {
                    expr
                },
            ),
        )
        .unwrap();
        for op in ["validate", "compile"] {
            let e = cli(root, &[op, "--offline"], false);
            assert_eq!(e["code"], "E_INVALID_STRUCTURE", "{e}");
            assert_eq!(e["source"], "registry.yaml");
            assert_eq!(e["field"], format!("/feature/0/lookup/where{path}"));
            assert_eq!(e["span"]["line"], 3, "{e}");
        }
    }
}

fn policies(root: &Path) {
    for (name, ty) in [("base", "NUMBER"), ("next", "INTEGER")] {
        let dir = root.join(name);
        fs::create_dir(&dir).unwrap();
        fs::write(
            dir.join("registry.yaml"),
            r#"codel: "0.1"
registry: [{when: "true", pipeline: p}]
pipeline:
  id: p
  decision:
    - {when: "facts.n >= 100", results: {outcome: APPROVE}}
    - {default: true, results: {outcome: REVIEW}}
"#,
        )
        .unwrap();
        fs::write(
            dir.join("input-schema.yaml"),
            format!("name: test\nfields: {{n: {{type: {ty}, required: true}}}}"),
        )
        .unwrap();
    }
}
fn rows(root: &Path, out: &str) -> Vec<Value> {
    fs::read_to_string(root.join(out).join("decisions.jsonl"))
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}

#[test]
fn comparison_checks_original_tokens_against_each_contract() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    policies(root);
    let request = r#"{"n":99.9999999999999999}"#;
    fs::write(root.join("next/request.json"), format!("[{request}]")).unwrap();
    fs::write(
        root.join("next/expected.json"),
        r#"[{"outcome":"APPROVE"}]"#,
    )
    .unwrap();
    assert_eq!(
        cli(root, &["test", "--offline", "-p", "next"], false)["code"],
        "E_INPUT_SCHEMA"
    );
    fs::write(root.join("base/request.json"), request).unwrap();
    assert_eq!(
        cli(
            root,
            &["diff", "--offline", "-p", "base", "--against", "next"],
            false
        )["code"],
        "E_INPUT_SCHEMA"
    );
    cli(
        root,
        &[
            "explain",
            "--offline",
            "-p",
            "base",
            "--record",
            "base.json",
        ],
        true,
    );
    // Historical Records have no separate digit evidence. Only the
    // first of these two legacy rows carries a fractional token.
    let mut legacy = read(&root.join("base.json"));
    assert_eq!(legacy["numeric_facts"]["n"], "99.9999999999999999");
    legacy.as_object_mut().unwrap().remove("numeric_facts");
    let original = legacy.to_string();
    let raw = original.replace(r#""facts":{"n":100.0}"#, &format!(r#""facts":{request}"#));
    assert_ne!(raw, original);
    fs::write(root.join("history.json"), format!("[{raw},{original}]")).unwrap();
    let diff = cli(
        root,
        &[
            "diff",
            "--offline",
            "-p",
            "base",
            "--against",
            "next",
            "--records",
            "history.json",
        ],
        true,
    );
    assert_eq!(diff["errors"]["candidate:E_INPUT_SCHEMA"], 1);
    assert_eq!(diff["unchanged"], 1);
    fs::write(
        root.join("dataset"),
        format!(
            r#"{{"schema_version":1,"kind":"record","id":"a","record":{raw}}}
{{"schema_version":1,"kind":"record","id":"b","record":{original}}}"#
        ),
    )
    .unwrap();
    cli(
        root,
        &[
            "backtest",
            "--output-format",
            "jsonl",
            "--offline",
            "--baseline",
            "base",
            "-p",
            "next",
            "--dataset",
            "dataset",
            "--output",
            "out",
        ],
        true,
    );
    let r = rows(root, "out");
    assert_eq!(r[0]["candidate"]["code"], "E_INPUT_SCHEMA");
    assert_eq!(r[0]["baseline"]["decision"]["outcome"], "APPROVE");
    assert_eq!(r[1]["status"], "comparable");
}

#[test]
fn event_input_errors_affect_one_side_and_one_row_only() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    policies(root);
    fs::write(root.join("dataset"),r#"{"schema_version":1,"kind":"event","id":"a","as_of":1,"facts":{"n":1.5},"observations":[]}
{"schema_version":1,"kind":"event","id":"b","as_of":2,"facts":{"n":1e-999},"observations":[]}
{"schema_version":1,"kind":"event","id":"overflow","as_of":3,"facts":{"n":1e400},"observations":[]}
{"schema_version":1,"kind":"event","id":"huge","as_of":4,"facts":{"n":18446744073709551616},"observations":[]}
{"schema_version":1,"kind":"event","id":"c","as_of":5,"facts":{"n":123},"observations":[]}"#).unwrap();
    for (out, base, candidate, extra) in [
        ("first", "base", "next", vec!["--workers", "2"]),
        (
            "second",
            "next",
            "base",
            vec![
                "--mode",
                "continuous",
                "--initial-state",
                "empty",
                "--project-facts",
            ],
        ),
    ] {
        let mut args = vec![
            "backtest",
            "--output-format",
            "jsonl",
            "--offline",
            "--baseline",
            base,
            "-p",
            candidate,
            "--dataset",
            "dataset",
            "--output",
            out,
        ];
        args.extend(extra);
        cli(root, &args, true);
        let r = rows(root, out);
        assert_eq!(r.len(), 5);
        let (bad, good) = if candidate == "next" {
            ("candidate", "baseline")
        } else {
            ("baseline", "candidate")
        };
        for row in &r[..2] {
            assert_eq!(row[bad]["code"], "E_INPUT_SCHEMA", "{row}");
            assert_eq!(row[bad]["observations_used"], json!([]));
            assert_eq!(row[good]["decision"]["outcome"], "REVIEW");
        }
        for row in &r[2..4] {
            for side in [bad, good] {
                assert_eq!(row[side]["code"], "E_INPUT_SCHEMA", "{row}");
                assert_eq!(row[side]["observations_used"], json!([]));
            }
        }
        assert_eq!(r[4]["status"], "comparable");
    }
}

#[test]
fn event_overflow_does_not_relax_envelope_or_projected_fields() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    policies(root);
    let event = r#"{"schema_version":1,"kind":"event","id":"a","as_of":1,"facts":{"n":123,"extra":1e400},"observations":[]}"#;
    let args = [
        "backtest",
        "--output-format",
        "jsonl",
        "--offline",
        "-p",
        "next",
        "--dataset",
        "dataset",
        "--project-facts",
        "--output",
        "out",
    ];
    for bad in [
        event.replace("123", "1e+"),
        event.replace(r#""as_of":1"#, r#""as_of":1e400"#),
        event.replace("123", r#"123,"n":1"#),
        event.replace("123", r#"123,"n":1e400"#),
        event.replace("[]", "[1e400]"),
    ] {
        fs::write(root.join("dataset"), bad).unwrap();
        assert_eq!(cli(root, &args, false)["code"], "E_DATASET");
        assert!(!root.join("out").exists());
    }
    fs::write(root.join("dataset"), event).unwrap();
    cli(root, &args, true);
    assert_eq!(
        rows(root, "out")[0]["candidate"]["decision"]["outcome"],
        "APPROVE"
    );
}

#[test]
fn rejected_numbers_replay_and_compare_without_trusting_the_error_label() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    policies(root);
    fs::write(root.join("next/request.json"), r#"{"n":123}"#).unwrap();
    let mut saved = vec![];
    let mut dataset = String::new();
    for (i, token) in [
        "1.5",
        "99.9999999999999999",
        "1e-999",
        "1e400",
        r#""oops""#,
        "123",
    ]
    .iter()
    .enumerate()
    {
        let suite=r#"{"as_of":1,"calls":[],"responses":{},"cases":[{"name":"bad","facts":{"n":TOKEN},"error":"E_INPUT_SCHEMA","calls":[]}]}"#.replace("TOKEN",token);
        fs::write(root.join("suite.json"), suite).unwrap();
        let mut args = vec!["explain", "--offline", "-p", "next", "--record", "r.json"];
        let ok = *token == "123";
        if !ok {
            args.extend(["--fixture", "suite.json", "--fixture-case", "bad"]);
        }
        cli(root, &args, ok);
        let rec = read(&root.join("r.json"));
        let result = cli(
            root,
            &["replay", "--offline", "-p", "next", "--record", "r.json"],
            ok,
        );
        if ok {
            assert!(rec.get("rejected_facts").is_none());
        } else {
            assert_eq!(result["code"], "E_INPUT_SCHEMA", "{token}");
        }
        dataset.push_str(&format!(
            "{}\n",
            json!({"schema_version":1,"kind":"record","id":i.to_string(),"record":rec})
        ));
        saved.push(rec);
    }
    fs::write(root.join("history.json"), json!(saved).to_string()).unwrap();
    fs::write(root.join("dataset"), dataset).unwrap();
    let diff = [
        "diff",
        "--offline",
        "-p",
        "next",
        "--against",
        "base",
        "--records",
        "history.json",
    ];
    let report = cli(root, &diff, true);
    assert_eq!(report["errors"]["baseline:E_INPUT_SCHEMA"], 5, "{report}");
    assert_eq!(report["unchanged"], 1);
    let backtest = [
        "backtest",
        "--output-format",
        "jsonl",
        "--offline",
        "-p",
        "base",
        "--baseline",
        "next",
        "--dataset",
        "dataset",
        "--output",
        "out",
    ];
    cli(root, &backtest, true);
    let results = rows(root, "out");
    for (i, row) in results[..5].iter().enumerate() {
        assert_eq!(row["baseline"]["code"], "E_INPUT_SCHEMA");
        assert_eq!(
            row["candidate"]["status"],
            if i < 3 { "ok" } else { "error" },
            "{row}"
        );
    }
    assert_eq!(results[5]["status"], "comparable");
    for field in ["revision", "facts", "trace", "result", "rejected_facts"] {
        let mut fake = saved[0].clone();
        fake[field] = match field {
            "revision" => json!("wrong"),
            "trace" => json!([]),
            "rejected_facts" => json!({"n":"123"}),
            _ => saved.last().unwrap()[field].clone(),
        };
        fs::write(root.join("history.json"), fake.to_string()).unwrap();
        let code = cli(root, &diff, false)["code"].clone();
        assert!(
            code == "E_REPLAY" || code == "E_INPUT_SCHEMA",
            "{fake} {code}"
        );
    }
}

#[test]
fn projected_overflow_preserves_nested_siblings_on_each_side() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    policies(root);
    for role in ["base", "next"] {
        let file = root.join(role).join("registry.yaml");
        fs::write(
            &file,
            fs::read_to_string(&file)
                .unwrap()
                .replace("facts.n", "facts.obj.n"),
        )
        .unwrap();
        let extra = if role == "base" {
            ", extra: {type: INTEGER, required: false}"
        } else {
            ""
        };
        fs::write(root.join(role).join("input-schema.yaml"),
            "name: t\nfields: {obj: {type: OBJECT, required: true, fields: {n: {type: INTEGER, required: true}EXTRA}}}".replace("EXTRA",extra)).unwrap();
    }
    let mut data = String::new();
    for (i, n) in ["1e400", &"9".repeat(320), "18446744073709551616", "1"]
        .iter()
        .enumerate()
    {
        data.push_str(&format!(r#"{{"schema_version":1,"kind":"event","id":"{i}","as_of":{i},"facts":{{"obj":{{"n":123,"extra":{n}}}}},"observations":[]}}
"#));
    }
    fs::write(root.join("dataset"), data).unwrap();
    for (out, base, next, extra) in [
        ("strict", "base", "next", vec![]),
        ("forward", "base", "next", vec!["--project-facts"]),
        (
            "reverse",
            "next",
            "base",
            vec![
                "--project-facts",
                "--mode",
                "continuous",
                "--initial-state",
                "empty",
            ],
        ),
    ] {
        let mut args = vec![
            "backtest",
            "--output-format",
            "jsonl",
            "--offline",
            "--baseline",
            base,
            "-p",
            next,
            "--dataset",
            "dataset",
            "--output",
            out,
        ];
        args.extend(extra);
        cli(root, &args, true);
        let rows = rows(root, out);
        assert_eq!(rows.len(), 4);
        let (with_extra, without) = if base == "base" {
            ("baseline", "candidate")
        } else {
            ("candidate", "baseline")
        };
        for (i, row) in rows.iter().enumerate() {
            if i < 3 {
                assert_eq!(row[with_extra]["code"], "E_INPUT_SCHEMA")
            } else {
                assert_eq!(row[with_extra]["status"], "ok")
            }
            if out == "strict" {
                assert_eq!(row[without]["code"], "E_INPUT_SCHEMA")
            } else {
                assert_eq!(row[without]["decision"]["outcome"], "APPROVE", "{row}")
            }
        }
    }
}

#[test]
fn rejected_fixture_keeps_sibling_tokens_for_stricter_candidate() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    policies(root);
    for (role, first, second) in [("base", "INTEGER", "NUMBER"), ("next", "NUMBER", "INTEGER")] {
        fs::write(root.join(role).join("input-schema.yaml"),format!("name: t\nfields: {{other: {{type: {first}, required: true}}, n: {{type: {second}, required: true}}}}")).unwrap();
    }
    fs::write(root.join("base/request.json"), r#"{"other":1,"n":1}"#).unwrap();
    let mut data = String::new();
    for (i, token) in ["99.9999999999999999", "1e-999", "1.5", "1.25e2"]
        .iter()
        .enumerate()
    {
        let suite=r#"{"as_of":1,"calls":[],"responses":{},"cases":[{"name":"bad","facts":{"other":1.5,"n":TOKEN},"error":"E_INPUT_SCHEMA","calls":[]}]}"#.replace("TOKEN",token);
        fs::write(root.join("suite.json"), suite).unwrap();
        cli(
            root,
            &[
                "explain",
                "--offline",
                "-p",
                "base",
                "--record",
                "r.json",
                "--fixture",
                "suite.json",
                "--fixture-case",
                "bad",
            ],
            false,
        );
        let mut rec = read(&root.join("r.json"));
        assert_eq!(rec["rejected_facts"]["n"], *token);
        data.push_str(&format!(
            "{}\n",
            json!({"schema_version":1,"kind":"record","id":i.to_string(),"record":rec})
        ));
        rec["rejected_facts"]["n"] = json!("73");
        fs::write(root.join("bad.json"), rec.to_string()).unwrap();
        assert_eq!(
            cli(
                root,
                &["replay", "--offline", "-p", "base", "--record", "bad.json"],
                false
            )["code"],
            "E_REPLAY"
        );
    }
    fs::write(root.join("dataset"), data).unwrap();
    cli(
        root,
        &[
            "backtest",
            "--output-format",
            "jsonl",
            "--offline",
            "--baseline",
            "base",
            "-p",
            "next",
            "--dataset",
            "dataset",
            "--output",
            "out",
        ],
        true,
    );
    let rows = rows(root, "out");
    assert_eq!(rows.len(), 4);
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(row["baseline"]["code"], "E_INPUT_SCHEMA");
        if i < 3 {
            assert_eq!(row["candidate"]["code"], "E_INPUT_SCHEMA", "{row}")
        } else {
            assert_eq!(row["candidate"]["decision"]["outcome"], "APPROVE")
        }
    }
}

#[test]
fn inherited_and_accepted_numbers_survive_record_replay_and_candidate_checks() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    policies(root);
    for (role, other, n) in [("base", "INTEGER", "NUMBER"), ("next", "NUMBER", "INTEGER")] {
        fs::write(root.join(role).join("input-schema.yaml"),format!("name: t\nfields: {{other: {{type: {other}, required: true}}, n: {{type: {n}, required: true}}}}")).unwrap();
    }
    let mut dataset = String::new();
    for (index, token) in ["99.9999999999999999", "1e-999", "1.25e2"]
        .into_iter()
        .enumerate()
    {
        fs::write(
            root.join("base/request.json"),
            format!(r#"{{"other":1,"n":{token}}}"#),
        )
        .unwrap();
        for kind in ["inherited", "accepted", "overridden"] {
            let mut args = vec!["explain", "--offline", "-p", "base", "--record", "r.json"];
            if kind != "accepted" {
                let fields = if kind == "overridden" {
                    json!({"other":1.5,"n":100})
                } else {
                    json!({"other":1.5})
                };
                let suite = json!({"as_of":1,"calls":[],"responses":{},"cases":[{"name":"bad","facts":fields,"error":"E_INPUT_SCHEMA","calls":[]}]});
                fs::write(root.join("suite.json"), suite.to_string()).unwrap();
                args.extend(["--fixture", "suite.json", "--fixture-case", "bad"]);
            }
            cli(root, &args, kind == "accepted");
            let mut rec = read(&root.join("r.json"));
            if kind == "inherited" {
                assert_eq!(rec["rejected_facts"]["n"], token);
            }
            if kind == "overridden" {
                assert_eq!(rec["rejected_facts"]["n"], "100");
            }
            dataset.push_str(&format!("{}\n",json!({"schema_version":1,"kind":"record","id":format!("{index}-{kind}"),"record":rec})));
            if kind == "accepted" && index < 2 {
                assert_eq!(rec["numeric_facts"]["n"], token);
                rec["numeric_facts"]["n"] = json!("1.0");
                fs::write(root.join("forged.json"), rec.to_string()).unwrap();
                assert_eq!(
                    cli(
                        root,
                        &[
                            "replay",
                            "--offline",
                            "-p",
                            "base",
                            "--record",
                            "forged.json"
                        ],
                        false
                    )["code"],
                    "E_REPLAY"
                );
            }
        }
    }
    fs::write(root.join("dataset"), dataset).unwrap();
    cli(
        root,
        &[
            "backtest",
            "--output-format",
            "jsonl",
            "--offline",
            "--baseline",
            "base",
            "-p",
            "next",
            "--dataset",
            "dataset",
            "--output",
            "out",
        ],
        true,
    );
    let results = rows(root, "out");
    assert_eq!(results.len(), 9);
    for (i, row) in results.iter().enumerate() {
        if i < 6 && i % 3 != 2 {
            assert_eq!(row["candidate"]["code"], "E_INPUT_SCHEMA", "{row}");
        } else {
            assert_eq!(row["candidate"]["decision"]["outcome"], "APPROVE", "{row}");
        }
    }
}

#[test]
fn effective_fixture_fields_and_direct_rejections_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    policies(root);
    let file = root.join("next/request.json");
    let record = root.join("r.json");
    let suite = json!({"as_of":7,"responses":{},"calls":[],"cases":[
        {"name":"good","facts":{"n":100},"calls":[],"expected":{"outcome":"APPROVE"}},
        {"name":"bad","facts":{"n":1.5},"calls":[],"error":"E_INPUT_SCHEMA"}
    ]});
    fs::write(root.join("suite.json"), suite.to_string()).unwrap();
    let direct = ["explain", "--offline", "-p", "next", "--record", "r.json"];
    for invalid in [
        "[1]",
        "[1.5]",
        "[1e400]",
        r#"[{"n":1.5}]"#,
        "null",
        "true",
        "1e400",
    ] {
        fs::write(&file, invalid).unwrap();
        let mut args = direct.to_vec();
        for _ in 0..2 {
            assert_eq!(
                cli(root, &args, false)["code"],
                "E_INPUT_SCHEMA",
                "{invalid}"
            );
            assert!(!record.exists());
            args.extend(["--fixture", "suite.json", "--fixture-case", "good"]);
        }
    }
    for token in ["1.5", "1e400", "1e-999", "99.9999999999999999", r#""bad""#] {
        fs::write(&file, format!(r#"{{"n":{token}}}"#)).unwrap();
        for case in ["", "good", "bad"] {
            let mut args = direct.to_vec();
            if !case.is_empty() {
                args.extend(["--fixture", "suite.json", "--fixture-case", case]);
            }
            let result = cli(root, &args, case == "good");
            let rec = read(&record);
            assert_eq!(rec["observations"], json!([]));
            if case == "good" {
                assert_eq!(rec["facts"], json!({"n":100}));
                assert!(rec["numeric_facts"]["n"].is_null());
                assert!(rec["rejected_facts"]["n"].is_null());
                args[0] = "execute";
                args.drain(4..6);
                assert_eq!(cli(root, &args, true)["outcome"], "APPROVE");
            } else {
                assert_eq!(result["code"], "E_INPUT_SCHEMA");
                if case == "bad" || !token.starts_with('"') {
                    assert_eq!(
                        rec["rejected_facts"]["n"],
                        if case == "bad" { "1.5" } else { token }
                    );
                }
                assert_eq!(
                    cli(
                        root,
                        &["replay", "--offline", "-p", "next", "--record", "r.json"],
                        false
                    )["code"],
                    "E_INPUT_SCHEMA"
                );
            }
            fs::remove_file(&record).unwrap();
        }
    }
    for malformed in [r#"{"n":1e}"#, r#"{"n":1,"n":2}"#, r#"{"n":{"x":1,"x":2}}"#] {
        fs::write(&file, malformed).unwrap();
        let mut args = direct.to_vec();
        for fixture in [false, true] {
            if fixture {
                args.extend(["--fixture", "suite.json", "--fixture-case", "good"]);
            }
            assert_eq!(cli(root, &args, false)["code"], "E_INPUT_SCHEMA");
            assert!(!record.exists());
        }
    }
}

#[test]
fn backtest_preserves_wide_integer_rejections_after_string_validation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    policies(root);
    fs::write(
        root.join("next/input-schema.yaml"),
        "name: test\nfields: {n: {type: STRING, required: true}}",
    )
    .unwrap();
    fs::write(
        root.join("next/registry.yaml"),
        fs::read_to_string(root.join("base/registry.yaml"))
            .unwrap()
            .replace("facts.n >= 100", "true"),
    )
    .unwrap();
    let mut dataset = String::new();
    for token in ["18446744073709551616", "-9223372036854775809"] {
        fs::write(
            root.join("next/request.json"),
            format!(r#"{{"n":{token}}}"#),
        )
        .unwrap();
        assert_eq!(
            cli(
                root,
                &[
                    "explain",
                    "--offline",
                    "-p",
                    "next",
                    "--record",
                    "saved.json"
                ],
                false
            )["code"],
            "E_INPUT_SCHEMA"
        );
        let rec = read(&root.join("saved.json"));
        assert_eq!(rec["numeric_facts"]["n"], token);
        dataset.push_str(
            &json!({"schema_version":1,"kind":"record","id":token,"record":rec}).to_string(),
        );
        dataset.push('\n');
        fs::remove_file(root.join("saved.json")).unwrap();
    }
    fs::write(root.join("dataset"), dataset).unwrap();
    cli(
        root,
        &[
            "backtest",
            "--output-format",
            "jsonl",
            "--offline",
            "--mode",
            "independent",
            "--baseline",
            "next",
            "-p",
            "base",
            "--dataset",
            "dataset",
            "--output",
            "out",
        ],
        true,
    );
    let results = rows(root, "out");
    assert_eq!(results.len(), 2);
    for row in results {
        assert_eq!(row["candidate"]["code"], "E_INPUT_SCHEMA", "{row}");
    }
}
