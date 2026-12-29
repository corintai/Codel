use super::*;

fn resources(root: &Path, name: &str) -> std::path::PathBuf {
    let config = example().join(format!("../../config/{name}/resources.yaml"));
    let doc = codel::ResourceConfig::decode_yaml(&fs::read(config).unwrap()).unwrap();
    let path = root.join(format!("{name}.json"));
    fs::write(&path, doc.to_string()).unwrap();
    path
}

fn provider<'a>(doc: &'a mut Value, section: &str, name: &str) -> &'a mut Value {
    doc["provider"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|p| p[section].get(name).is_some())
        .unwrap()
}

fn run(root: &Path, policy: &Path, out: &str, flags: &[&str], status: i32) -> Value {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_codel"));
    cmd.current_dir(root)
        .args(["backtest", "--policy"])
        .arg(policy)
        .args(["--output", out, "--progress", "jsonl"])
        .args(flags);
    if !flags.contains(&"--baseline-run") {
        cmd.args(["--dataset", "samples.CSV"]);
    }
    let result = cmd.output().unwrap();
    if status != 0 {
        assert!(!root.join(out).exists());
        assert!(!String::from_utf8_lossy(&result.stderr).contains("\"evaluate\""));
    }
    check(result, status)
}

#[test]
fn csv_archives_original_bytes_and_replays_without_input_or_resources() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let p = root.join("policy");
    copy(example(), &p);
    let csv=concat!(
        "\u{feff}id,as_of,operation,transfer_id,sender_id,amount_cents,model.transfer_fraud_risk.probability,service.transfer_identity.status\r\n",
        "001,1767225600,transfer.submit,\"tx,\"\"7\"\"\",u1,125000,0.8,verified\r\n",
        "002,1767225600,transfer.submit,\"tx\n7\",u1,125000,0.8,\r\n",
        "003,1767225600,transfer.submit,tx/7,u1,125000,0.95,\r\n",
        "004,1767225600,transfer.submit,tx/7,u1,125000,,\r\n"
    );
    let path = root.join("samples.CSV");
    fs::write(&path, csv).unwrap();
    run(root, &p, "base", &["--save-baseline", "--workers", "3"], 0);
    let archived = root.join("base/inputs/samples.csv");
    assert_eq!(fs::read(&archived).unwrap(), csv.as_bytes());
    let manifest = read(&root.join("base/manifest.json"));
    assert_eq!(manifest["dataset_sha256"], digest(&path));
    assert_eq!(manifest["dataset_format"], "csv");
    assert_eq!(manifest["evidence_tier"], "csv_scenario");
    assert_eq!(manifest["output_format"], "sqlite");
    fs::remove_file(path).unwrap();
    let file = p.join("pipelines/transfer-verification.yaml");
    fs::write(
        &file,
        fs::read_to_string(&file)
            .unwrap()
            .replace(">= 0.95", ">= 0.98")
            .replace("< 0.95", "< 0.98"),
    )
    .unwrap();
    let flags = ["--baseline-run", "base"];
    run(root, &p, "db", &flags, 0);
    run(root, &p, "json", &[&flags[..], JSONL].concat(), 0);
    sqlite::equivalent(&root.join("json"), &root.join("db"));
    let rows = lines(&fs::read(root.join("json/decisions.jsonl")).unwrap());
    assert_eq!(rows[0]["id"], "001");
    assert_eq!(rows[0]["candidate"]["decision"]["outcome"], "APPROVE");
    assert_eq!(rows[0]["candidate"]["evidence_used"][0]["source"], "sample");
    assert_eq!(rows[1]["candidate"]["status"], "missing");
    assert_eq!(rows[2]["baseline"]["decision"]["outcome"], "DECLINE");
    assert_eq!(rows[2]["candidate"]["status"], "missing");
    assert_eq!(rows[3]["status"], "missing");
    assert_eq!(read(&root.join("json/summary.json"))["denominator"], 1);
    fs::write(&archived, csv.replace("verified", "failed")).unwrap();
    assert_eq!(run(root, &p, "bad", &flags, 1)["code"], "E_DATASET");
}

#[test]
fn csv_graph_list_aggregate_and_lookup() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("samples.CSV"),concat!(
        "id,as_of,operation,account_id,instrument,graph.fraud_account_links,list.flagged_payout_instruments,feature.devices,user_id,device_id,feature.device_risk_score\n",
        "1,100,payout.screen,a9,card_3,0,false,2,,,\n",
        "2,100,payout.screen,a9,card_3,2,true,2,,,\n",
        "3,100,device.score,,,,,,001,0007,89\n"
    )).unwrap();
    run(root, example(), "out", JSONL, 0);
    let rows = lines(&fs::read(root.join("out/decisions.jsonl")).unwrap());
    for (row, expected) in rows.iter().zip(["APPROVE", "DECLINE", "REVIEW"]) {
        assert_eq!(row["candidate"]["decision"]["outcome"], expected, "{row}");
    }
    assert_eq!(rows[2]["candidate"]["decision"]["set"]["risk_score"], 89);
    let path = root.join("samples.CSV");
    let csv = fs::read_to_string(&path).unwrap().replace(
        "graph.fraud_account_links,",
        "graph.fraud_account_links.count,",
    );
    fs::write(&path, csv).unwrap();
    run(root, example(), "expanded", JSONL, 0);
    assert_eq!(
        rows,
        lines(&fs::read(root.join("expanded/decisions.jsonl")).unwrap())
    );
}

#[test]
fn csv_validates_even_skipped_resources_and_reports_physical_lines() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let file = root.join("samples.CSV");
    for (header, cell) in [
        ("feature.devices.value", "1"),
        ("feature.devices", "-1"),
        ("feature.device_risk_score", "{}"),
        ("model.m", "7"),
        ("model.m.a.b", "7"),
        ("model.m.score", "[]"),
        ("list.denied.hit", "true"),
        ("list.denied", "yes"),
        ("graph.g.extra", "1"),
        ("graph.g.count", "1.5"),
        ("graph.g", "-1"),
        ("graph.g.complete", "1"),
        ("graph.g.complete", "true"),
        ("service.s", "1"),
    ] {
        fs::write(&file, format!("id,as_of,{header}\n1,1,{cell}\n")).unwrap();
        assert_eq!(run(root, example(), "bad", &[], 1)["code"], "E_DATASET");
    }
    for newline in ["\n", "\r\n", "\r"] {
        let csv = "id,as_of,user_id\n1,1,\"ab\ncd\"\n\n2,oops,u2\n".replace('\n', newline);
        fs::write(&file, csv).unwrap();
        assert_eq!(run(root, example(), "bad", &[], 1)["line"], 5);
    }
}

#[test]
fn csv_lookup_miss_is_distinct_from_absent_response() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(
        root.join("samples.CSV"),
        concat!(
            "id,as_of,operation,user_id,device_id,feature.device_risk_score\n",
            "1,100,device.score,u1,d1,null\n",
            "2,100,device.score,u1,d1,\n"
        ),
    )
    .unwrap();
    run(root, example(), "out", JSONL, 0);
    let rows = lines(&fs::read(root.join("out/decisions.jsonl")).unwrap());
    assert_eq!(rows[0]["candidate"]["decision"]["outcome"], "HOLD");
    assert_eq!(rows[1]["candidate"]["status"], "missing");
}

#[test]
fn csv_new_object_field_with_plain_text_only_fails_candidate() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write_policy(root, "new", SIMPLE, SCHEMA);
    let policy = Path::new("new");
    fs::write(
        root.join("samples.CSV"),
        "id,as_of,amount,context\n1,1,20,text\n",
    )
    .unwrap();
    run(
        root,
        policy,
        "base",
        &["--save-baseline", "--project-facts"],
        0,
    );
    let schema = "name: example\nfields:\n  amount: {type: INTEGER, required: true}\n  context:\n    type: OBJECT\n    required: true\n    fields:\n      code: {type: STRING, required: true}";
    write_policy(root, "new", SIMPLE, schema);
    run(
        root,
        policy,
        "out",
        &["--baseline-run", "base", "--output-format", "jsonl"],
        0,
    );
    let row = read(&root.join("out/decisions.jsonl"));
    assert_eq!(row["baseline"]["status"], "ok");
    assert_eq!(row["candidate"]["code"], "E_INPUT_SCHEMA");
}

#[test]
fn csv_rejects_bad_layout_before_evaluation_but_preserves_row_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write_policy(root, "new", SIMPLE, SCHEMA);
    let file = root.join("samples.CSV");
    for invalid in [
        "id,amount\na,2",
        "as_of,amount\n1,2",
        "id,as_of,amount,amount\na,1,2,2",
        "id,as_of,amount\na,1,2\na,2,3",
        "id,as_of,amount\na,no,1",
        "id,as_of,amount\na,1",
        "id,as_of,amount\n ,1,3",
        "id,as_of,service.a,service.a.b\n1,1,,",
        "id,as_of,amount,facts.amount\n1,1,2,2",
        "id,as_of,amount\na,1,\"2\nb,2,3\n",
        "id,as_of,amount\na,1,2\"3",
        "id,as_of,amount\na,1,\"2\"3",
        &format!("id,as_of,service.a{}\n1,1,2", ".x".repeat(1000)),
    ] {
        fs::write(&file, invalid).unwrap();
        assert_eq!(
            run(root, Path::new("new"), "bad", &[], 1)["code"],
            "E_DATASET"
        );
    }
    fs::write(
        &file,
        "id,as_of,amount\na,0,99.9999999999999999\nb,1,1e400\nc,1,abc\nd,1,1\n",
    )
    .unwrap();
    write_policy(root, "old", SIMPLE, &SCHEMA.replace("INTEGER", "NUMBER"));
    run(
        root,
        Path::new("new"),
        "out",
        &["--baseline", "old", "--output-format", "jsonl"],
        0,
    );
    let rows = lines(&fs::read(root.join("out/decisions.jsonl")).unwrap());
    assert_eq!(rows[0]["baseline"]["status"], "ok");
    for row in &rows[..3] {
        assert_eq!(row["candidate"]["code"], "E_INPUT_SCHEMA");
    }
    assert_eq!(rows[3]["status"], "comparable");
}

#[test]
fn csv_never_reuses_a_cell_for_another_call_or_changed_arguments() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let policy = Path::new("new");
    fs::write(
        root.join("samples.CSV"),
        "id,as_of,amount,service.s.score\na,1,20,5\n",
    )
    .unwrap();
    write_policy(root, "new", &services(&["1"], false), SCHEMA);
    run(root, policy, "base", &["--save-baseline"], 0);
    for (out, keys, parallel) in [
        ("changed", vec!["2"], false),
        ("again", vec!["1", "1"], false),
        ("parallel", vec!["1", "2"], true),
    ] {
        write_policy(root, "new", &services(&keys, parallel), SCHEMA);
        run(
            root,
            policy,
            out,
            &["--baseline-run", "base", "--output-format", "jsonl"],
            0,
        );
        let row = read(&root.join(out).join("decisions.jsonl"));
        assert_eq!(row["baseline"]["status"], "ok");
        assert_eq!(row["candidate"]["status"], "missing");
        assert_eq!(row["candidate"]["reason"], "unrecorded_call");
        assert!(row["candidate"].get("candidate_indices").is_none());
        if parallel {
            assert_eq!(row["candidate"]["observations_used"], json!([]));
        }
        assert!(row["diff"].is_null());
    }
}

#[test]
fn csv_continuous_uses_local_state_and_unchanged_sample_order() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write_policy(root, "new", COUNT, COUNT_SCHEMA);
    fs::write(
        root.join("samples.CSV"),
        "id,as_of,user\n1,100,001\n2,100,1\n3,100,001\n4,101,001\n",
    )
    .unwrap();
    run(
        root,
        Path::new("new"),
        "base",
        &[
            "--mode",
            "continuous",
            "--initial-state",
            "empty",
            "--save-baseline",
        ],
        0,
    );
    run(
        root,
        Path::new("new"),
        "out",
        &["--baseline-run", "base", "--output-format", "jsonl"],
        0,
    );
    let rows = lines(&fs::read(root.join("out/decisions.jsonl")).unwrap());
    assert_eq!(rows[2]["candidate"]["decision"]["outcome"], "REVIEW");
    assert_eq!(rows[3]["candidate"]["decision"]["outcome"], "DECLINE");
}

#[test]
fn terminal_summary_matches_comparable_pairs_and_preserves_receipts() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let invoke = |out: &str, flags: &[&str]| {
        let result = Command::new(env!("CARGO_BIN_EXE_codel"))
            .current_dir(root)
            .args(["backtest", "-p", "new", "--output", out])
            .args(flags)
            .output()
            .unwrap();
        assert!(result.status.success(), "{:?}", result.stderr);
        String::from_utf8(result.stdout).unwrap()
    };
    write_policy(root, "new", SIMPLE, &SCHEMA.replace("INTEGER", "NUMBER"));
    fs::write(
        root.join("samples.csv"),
        "id,as_of,amount\na,1,10\nb,2,20\nc,3,1.5\n",
    )
    .unwrap();
    let base = invoke(
        "base",
        &["--summary", "--dataset", "samples.csv", "--save-baseline"],
    );
    assert!(base.starts_with("\nBaseline saved") && base.contains("3 successful"));
    assert!(base.contains("base/results.sqlite") || base.contains("base\\results.sqlite"));
    assert!(!base.contains("comparable"));
    write_policy(root, "new", &condition("facts.amount >= 20"), SCHEMA);
    let replay = ["--baseline-run", "base"];
    let args = [&replay[..], &["--summary"]].concat();
    for (out, extra) in [("db", &[][..]), ("lines", JSONL)] {
        let text = invoke(out, &[&args[..], extra].concat());
        assert!(text.starts_with("\nPolicy comparison"));
        assert!(
            text.contains("2 comparable") && text.contains("1 excluded"),
            "{text}"
        );
        assert!(text.contains("Approval rate  100.00% -> 50.00%"));
        assert!(text.contains("APPROVE -> DECLINE  1"));
        assert!(text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .contains("APPROVE 2 1 -1 -50.00"));
        assert!(text.contains(if extra.is_empty() {
            "results.sqlite"
        } else {
            "summary.json"
        }));
    }
    for (out, flags) in [("pipe", &[][..]), ("receipt", &["--json"][..])] {
        let text = invoke(out, &[&replay[..], flags].concat());
        assert!(text.starts_with('{'));
        let receipt: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(receipt["status"], "completed");
        assert_eq!(receipt.as_object().unwrap().len(), 4);
    }

    fs::write(root.join("invalid.csv"), "id,as_of,amount\nc,3,invalid\n").unwrap();
    let empty = invoke(
        "empty",
        &["--summary", "--dataset", "invalid.csv", "--baseline", "new"],
    );
    assert!(empty.contains("No comparable samples."));
    assert!(!empty.contains('%') && !empty.contains("unchanged"));
}

#[test]
fn overwrite_is_explicit_and_replaces_only_complete_results() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write_policy(root, "new", SIMPLE, SCHEMA);
    let cli = |out: &str, flags: &[&str], status: i32| {
        let o = Command::new(env!("CARGO_BIN_EXE_codel"))
            .current_dir(root)
            .args([
                "backtest",
                "-p",
                "new",
                "--output",
                out,
                "--progress",
                "jsonl",
            ])
            .args(flags)
            .output()
            .unwrap();
        check(o, status)
    };
    let csv = root.join("samples.csv");
    let baseline = ["--save-baseline", "--dataset", "samples.csv"];
    let replace = [&baseline[..], &["--overwrite"]].concat();
    fs::write(&csv, "id,as_of,amount\na,1,1\n").unwrap();
    let first = cli("base", &baseline, 0);
    let err = cli("base", &baseline, 1);
    assert_eq!(err["code"], "E_OUTPUT");
    assert_eq!(err["output"], "base");
    assert!(err["message"].as_str().unwrap().contains("already exists"));
    assert!(err["message"].as_str().unwrap().contains("--overwrite"));
    let db = root.join("base/results.sqlite");
    let hash = digest(&db);
    fs::write(&csv, "invalid\n").unwrap();
    assert_eq!(cli("base", &replace, 1)["code"], "E_DATASET");
    assert_eq!(digest(&db), hash);
    assert_eq!(
        read(&root.join("base/manifest.json"))["run_id"],
        first["run_id"]
    );
    fs::write(&csv, "id,as_of,amount\nb,2,2\n").unwrap();
    let second = cli("base", &replace, 0);
    assert_ne!(first["run_id"], second["run_id"]);
    assert_eq!(digest(&root.join("base/inputs/samples.csv")), digest(&csv));
    let compare = ["--baseline-run", "base", "--overwrite"];
    assert_eq!(cli("base", &compare, 1)["code"], "E_OUTPUT");
    cli("out", &compare, 0);
    cli("out", &[&compare[..], JSONL].concat(), 0);
    assert!(!root.join("out/results.sqlite").exists());
    assert_eq!(read(&root.join("out/decisions.jsonl"))["id"], "b");
    cli("out", &compare, 0);
    assert!(!root.join("out/decisions.jsonl").exists());
    assert!(root.join("out/results.sqlite").exists());
    for name in ["base/inputs/notes", "out/notes"] {
        fs::write(root.join(name), "keep").unwrap();
        let out = name.split('/').next().unwrap();
        assert_eq!(cli(out, &replace, 1)["code"], "E_OUTPUT");
        assert_eq!(fs::read(root.join(name)).unwrap(), b"keep");
    }
    assert_eq!(cli("samples.csv", &replace, 1)["code"], "E_OUTPUT");
    assert_eq!(cli("new", &replace, 1)["code"], "E_OUTPUT");
}

#[test]
fn csv_catalog_projection_preserves_identity_in_both_directions() {
    let fraud = concat!(
        "id,as_of,operation,transfer_id,sender_id,amount_cents,model.transfer_fraud_risk.probability,service.transfer_identity.status,account_id,instrument,graph.fraud_account_links,list.flagged_payout_instruments,feature.devices\n",
        "a,100,transfer.submit,tx_1,u1,125000,0.8,verified,,,,,\n",
        "b,100,payout.screen,,,,,,a9,card_3,0,false,2\n"
    );
    let risk = include_str!("../../../../examples/test/risk/underwrite/samples.csv");
    for (name, csv, count) in [("risk", risk, 3), ("fraud", fraud, 2)] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let policy = example().with_file_name(name);
        let catalog = resources(root, name);
        let cat = catalog.to_str().unwrap();
        fs::write(root.join("samples.CSV"), csv).unwrap();
        run(root, &policy, "base", &["--save-baseline"], 0);
        run(
            root,
            &policy,
            "forward",
            &[
                "--baseline-run",
                "base",
                "--resources",
                cat,
                "--output-format",
                "jsonl",
            ],
            0,
        );
        run(
            root,
            &policy,
            "reverse",
            &[
                "--baseline",
                policy.to_str().unwrap(),
                "--baseline-resources",
                cat,
                "--output-format",
                "jsonl",
            ],
            0,
        );
        for out in ["forward", "reverse"] {
            let report = read(&root.join(out).join("summary.json"));
            assert_eq!(report["denominator"], count, "{name} {out}: {report}");
            assert_eq!(report["changed"], 0);
        }
    }
}

#[test]
fn csv_does_not_merge_conflicting_bound_list_modes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let original = resources(root, "fraud");
    let mut catalog = read(&original);
    provider(&mut catalog, "lists", "flagged_payout_instruments")["lists"]
        ["flagged_payout_instruments"]["match_type"] = json!("PREFIX");
    fs::write(root.join("prefix.json"), catalog.to_string()).unwrap();
    fs::write(root.join("samples.CSV"), concat!(
        "id,as_of,operation,account_id,instrument,graph.fraud_account_links,list.flagged_payout_instruments,feature.devices\n",
        "a,100,payout.screen,a9,card_3,0,false,2\n"
    )).unwrap();
    run(
        root,
        example(),
        "base",
        &["--save-baseline", "--resources", original.to_str().unwrap()],
        0,
    );
    run(
        root,
        example(),
        "out",
        &[
            "--baseline-run",
            "base",
            "--resources",
            "prefix.json",
            "--output-format",
            "jsonl",
        ],
        0,
    );
    let row = read(&root.join("out/decisions.jsonl"));
    assert_eq!(row["baseline"]["status"], "ok");
    assert_eq!(row["candidate"]["status"], "missing");
    assert_eq!(
        row["candidate"]["resource_id"],
        "flagged_payout_instruments"
    );
}

#[test]
fn csv_catalog_checks_skipped_columns_and_numeric_bounds() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for (name, header, cell, line) in [
        ("risk", "feature.unknown", "", 1),
        ("risk", "feature.credit_points", "not_an_int", 2),
        ("risk", "feature.max_days_late", "3.5", 2),
        ("fraud", "model.transfer_fraud_risk.probability", "oops", 2),
        ("fraud", "service.transfer_identity.status", "3", 2),
        ("fraud", "service.transfer_identity.verify.status", "", 1),
    ] {
        let p = example().with_file_name(name);
        let catalog = resources(root, name);
        fs::write(
            root.join("samples.CSV"),
            format!("id,as_of,{header}\na,1,{cell}\n"),
        )
        .unwrap();
        let e = run(
            root,
            &p,
            "bad",
            &["--resources", catalog.to_str().unwrap()],
            1,
        );
        assert_eq!(e["code"], "E_DATASET");
        assert_eq!(e["column"], 3);
        assert_eq!(e["line"], line);
        if line == 2 {
            run(root, &p, "base", &["--save-baseline"], 0);
            let e = run(
                root,
                &p,
                "bad",
                &[
                    "--baseline-run",
                    "base",
                    "--resources",
                    catalog.to_str().unwrap(),
                ],
                1,
            );
            assert_eq!(e["line"], 2);
            fs::rename(root.join("base"), root.join(header)).unwrap();
        }
    }
    for (key, value) in [
        ("feature.device_risk_score", "18446744073709551616"),
        ("feature.device_risk_score", "-18446744073709551616"),
        (
            "service.transfer_identity.status",
            r#""{""n"":[9007199254740992]}""#,
        ),
        (
            "service.transfer_identity.status",
            r#""{""n"":[18446744073709551616]}""#,
        ),
    ] {
        fs::write(
            root.join("samples.CSV"),
            format!("id,as_of,{key}\na,1,{value}\n"),
        )
        .unwrap();
        assert_eq!(run(root, example(), "bad", &[], 1)["line"], 2);
    }
}

#[test]
fn csv_new_fields_preserve_baseline_paths_and_isolate_bad_text() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write_policy(root, "old", SIMPLE, SCHEMA);
    let schema = "name: example\nfields:\n  amount: {type: INTEGER, required: true}\n  context:\n    type: OBJECT\n    required: false\n    fields:\n      code: {type: STRING, required: true}\n  tags: {type: ARRAY, items: STRING, required: false}";
    write_policy(root, "new", SIMPLE, schema);
    fs::write(
        root.join("samples.CSV"),
        concat!(
            "id,as_of,amount,context,tags\n",
            "a,1,20,,\n",
            "b,1,20,\"{\"\"code\"\":\"\"A\"\"}\",\n",
            "c,1,20,{placeholder},\n",
            "d,1,20,,[VIP]\n",
            "e,1,20,\"{\"\"code\"\":\"\"A\"\",\"\"extra\"\":1e400}\",\n",
        ),
    )
    .unwrap();
    for (base, extra) in [
        ("sql", &[][..]),
        ("lines", JSONL),
        ("project", &["--project-facts"][..]),
    ] {
        run(
            root,
            Path::new("old"),
            base,
            &[extra, &["--save-baseline"]].concat(),
            0,
        );
        let out = format!("{base}-cmp");
        run(
            root,
            Path::new("new"),
            &out,
            &["--baseline-run", base, "--output-format", "jsonl"],
            0,
        );
        let rows = lines(&fs::read(root.join(out).join("decisions.jsonl")).unwrap());
        assert_eq!(rows[0]["status"], "comparable");
        assert_eq!(rows[1]["candidate"]["status"], "ok");
        assert_eq!(rows[2]["candidate"]["code"], "E_INPUT_SCHEMA");
        assert_eq!(rows[3]["candidate"]["code"], "E_INPUT_SCHEMA");
        if base == "project" {
            assert_eq!(rows[4]["status"], "comparable");
        } else {
            assert_eq!(
                rows[1]["baseline"]["input_fields"],
                json!(["/amount", "/context"])
            );
        }
    }
}

#[test]
fn csv_empty_string_is_distinct_from_missing_and_progress_is_bounded() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write_policy(
        root,
        "p",
        SIMPLE,
        "name: example\nfields: {note: {type: STRING, required: true}}",
    );
    let mut csv = format!(
        "id,as_of,note\r\n1,1,\r\n2,2,\"\"\r\n3,3,\"{}\nword\"\r\n",
        "x".repeat(9000)
    );
    for i in 4..=2050 {
        csv.push_str(&format!("{i},1,\"\"\r\n"));
    }
    fs::write(root.join("samples.CSV"), csv).unwrap();
    run(root, Path::new("p"), "out", JSONL, 0);
    let report = read(&root.join("out/summary.json"));
    assert_eq!(report["error"], 1, "{report}");
    assert_eq!(report["denominator"], 2049);
}

#[test]
fn csv_state_only_changes_are_visible_in_summary() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write_policy(root, "old", COUNT, COUNT_SCHEMA);
    write_policy(
        root,
        "new",
        &COUNT.replace("value: 1", "value: 2"),
        COUNT_SCHEMA,
    );
    fs::write(
        root.join("samples.csv"),
        "id,as_of,user\na,1,alice\nb,2,bob\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_codel"))
        .current_dir(root)
        .args([
            "backtest",
            "-p",
            "new",
            "--baseline",
            "old",
            "--dataset",
            "samples.csv",
            "--mode",
            "continuous",
            "--initial-state",
            "empty",
            "--summary",
            "--output",
            "out",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("Samples with changed State writes  2"),
        "{text}"
    );
    assert!(text.contains("0 outcomes changed"));
}

#[test]
fn backtest_global_options_preserve_usage_json() {
    for globals in [
        &["--offline"][..],
        &["--home", "backtest", "--no-daemon"],
        &["--home=test", "--evidence"],
        &["--with-revision"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_codel"))
            .args(globals)
            .args(["backtest", "--unknown-flag"])
            .output()
            .unwrap();
        assert_eq!(check(out, 2)["code"], "E_USAGE");
    }
}

#[test]
fn overwrite_validates_legacy_hashes_and_protects_saved_inputs() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write_policy(root, "p", SIMPLE, SCHEMA);
    fs::write(root.join("samples.CSV"), "id,as_of,amount\na,1,5\n").unwrap();
    let p = Path::new("p");
    run(root, p, "base", &["--save-baseline"], 0);
    assert_eq!(
        run(root, p, "base/nested", &["--baseline-run", "base"], 1)["code"],
        "E_OUTPUT"
    );
    run(root, p, "legacy", JSONL, 0);
    let path = root.join("legacy/manifest.json");
    let mut m = read(&path);
    for k in ["output_format", "decisions_sha256"] {
        m.as_object_mut().unwrap().remove(k);
    }
    fs::write(path, m.to_string()).unwrap();
    let file = root.join("legacy/errors.jsonl");
    fs::write(&file, "keep").unwrap();
    let failed = Command::new(env!("CARGO_BIN_EXE_codel"))
        .current_dir(root)
        .args([
            "backtest",
            "-p",
            "p",
            "--dataset",
            "samples.CSV",
            "--overwrite",
            "--output",
            "legacy",
        ])
        .output()
        .unwrap();
    assert_eq!(check(failed, 1)["code"], "E_OUTPUT");
    assert_eq!(fs::read(&file).unwrap(), b"keep");
    fs::write(file, "").unwrap();
    run(root, p, "legacy", &["--overwrite"], 0);
    assert!(root.join("legacy/results.sqlite").exists());
}

#[test]
fn csv_changed_fact_types_empty_strings_and_duplicate_keys_are_side_local() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let new = Path::new("new");
    let schema = "name: example\nfields:\n  ctx:\n    type: OBJECT\n    required: false\n    fields:\n      k: {type: STRING, required: true}\n  note: {type: STRING, required: true}";
    write_policy(root,"old",SIMPLE,"name: example\nfields: {ctx: {type: STRING, required: false}, note: {type: INTEGER, required: false}}");
    write_policy(root, "new", SIMPLE, schema);
    fs::write(
        root.join("samples.CSV"),
        concat!(
            "id,as_of,ctx,note\n",
            "1,10,\"{\"\"k\"\":\"\"A\"\"}\",12\n",
            "2,11,\"\",\"\"\n",
            "3,12,\"{\"\"k\"\":\"\"A\"\",\"\"k\"\":\"\"B\"\"}\",42\n"
        ),
    )
    .unwrap();
    run(root, Path::new("old"), "base", &["--save-baseline"], 0);
    run(root, new, "alone", JSONL, 0);
    run(
        root,
        new,
        "pair",
        &["--baseline-run", "base", "--output-format", "jsonl"],
        0,
    );
    let alone = lines(&fs::read(root.join("alone/decisions.jsonl")).unwrap());
    let pair = lines(&fs::read(root.join("pair/decisions.jsonl")).unwrap());
    for i in 0..3 {
        assert_eq!(pair[i]["candidate"], alone[i]["candidate"]);
        assert_eq!(pair[i]["baseline"]["status"], "ok");
    }
    assert_eq!(pair[0]["status"], "comparable");
    assert_eq!(pair[1]["status"], "comparable");
    assert_eq!(pair[2]["candidate"]["code"], "E_INPUT_SCHEMA");
    let e = run(
        root,
        new,
        "missing-parent/out",
        &["--baseline-run", "base"],
        1,
    );
    assert_eq!(e["output"], "missing-parent/out");
    assert!(e["message"].as_str().unwrap().contains("parent"));
}

fn report_policy(root: &Path, name: &str, target: &str, skipped: Option<&str>) {
    let mut steps = format!(
        "  step:\n    - id: read_report\n      {target}\n      params: {{id: '${{facts.subject}}'}}\n"
    );
    if let Some(other) = skipped {
        steps.push_str(&format!(
            "      next: unused\n    - id: unused\n      service: {other}\n      when: 'false'\n      params: {{id: '${{facts.subject}}'}}\n"
        ));
    }
    let doc = SIMPLE.replace(
        "  decision:",
        &format!("{steps}      next: end\n  decision:"),
    );
    write_policy(
        root,
        name,
        &doc,
        "name: example\nfields: {subject: {type: STRING, required: true}}",
    );
}

const INCOME_CSV: &str = "id,as_of,subject,service.borrower_records.monthly\na,100,alice,5000\n";

#[test]
fn csv_resolves_dotted_resource_ids_and_rejects_ambiguous_headers() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let csv = root.join("samples.CSV");
    report_policy(root, "m", "model: risk.records", None);
    fs::write(
        &csv,
        "id,as_of,subject,model.risk.records.value\na,100,alice,4\n",
    )
    .unwrap();
    run(root, Path::new("m"), "model", JSONL, 0);
    assert_eq!(
        read(&root.join("model/decisions.jsonl"))["candidate"]["status"],
        "ok"
    );

    report_policy(root, "long", "service: risk.records.income", None);
    report_policy(
        root,
        "both",
        "service: risk.credit",
        Some("risk.records.income"),
    );
    fs::write(&csv, INCOME_CSV.replace("borrower_records", "risk.records")).unwrap();
    let mut catalog = read(&resources(root, "risk"));
    let http = provider(&mut catalog, "services", "borrower_records");
    let service = http["services"]["borrower_records"].take();
    http["services"] = json!({"risk": service, "risk.records": service});
    fs::write(root.join("cat.json"), catalog.to_string()).unwrap();
    let cat = ["--resources", "cat.json", "--output-format", "jsonl"];
    for (out, flags) in [("bound", cat.as_slice()), ("unbound", JSONL)] {
        run(root, Path::new("long"), out, flags, 0);
        let row = read(&root.join(out).join("decisions.jsonl"));
        assert_eq!(row["candidate"]["status"], "ok");
        assert_eq!(
            row["candidate"]["evidence_used"][0]["source_id"],
            "service.risk.records"
        );
    }
    let e = run(root, Path::new("both"), "ambiguous", JSONL, 1);
    assert!(e["message"].as_str().unwrap().contains("ambiguous"));
    assert_eq!(e["code"], "E_DATASET");
    assert_eq!(
        (e["line"].as_u64(), e["column"].as_u64()),
        (Some(1), Some(4))
    );
    // The Catalog rules out a nested field on the shorter Service.
    run(root, Path::new("both"), "resolved", &cat, 0);
    assert_eq!(
        read(&root.join("resolved/decisions.jsonl"))["candidate"]["status"],
        "missing"
    );
}

#[test]
fn csv_service_identity_ignores_another_unused_operation() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let service = "service: borrower_records.income";
    report_policy(root, "old", service, None);
    report_policy(root, "new", service, Some("borrower_records.credit"));
    fs::write(root.join("samples.CSV"), INCOME_CSV).unwrap();
    let catalog = resources(root, "risk");
    let cat = catalog.to_str().unwrap();
    for (out, flags) in [
        ("unbound", vec![]),
        (
            "bound",
            vec!["--resources", cat, "--baseline-resources", cat],
        ),
    ] {
        run(
            root,
            Path::new("new"),
            out,
            &[&["--baseline", "old"][..], &flags, JSONL].concat(),
            0,
        );
        let row = read(&root.join(out).join("decisions.jsonl"));
        assert_eq!(row["status"], "comparable", "{row}");
        assert_eq!(row["diff"]["changed"], false);
    }
}

#[test]
fn csv_lookup_rechecks_bound_responses_after_a_catalog_change() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let rules = SIMPLE.replace(
        "results: {outcome: APPROVE}",
        r#"results: {outcome: APPROVE, set: {score: "${feature.credit_points}"}}"#,
    ) + include_str!("../../../../examples/policies/risk/features/credit.yaml");
    write_policy(
        root,
        "p",
        &rules,
        "name: example\nfields: {subject: {type: STRING, required: true}}",
    );
    let original = resources(root, "risk");
    let mut catalog = read(&original);
    provider(&mut catalog, "feature_sources", "borrower_profiles")["feature_sources"]
        ["borrower_profiles"]["fields"]["credit_points"]["type"] = json!("STRING");
    fs::write(root.join("new.json"), catalog.to_string()).unwrap();
    fs::write(
        root.join("samples.CSV"),
        "id,as_of,subject,feature.credit_points\na,1,alice,700\nb,2,bob,high\n",
    )
    .unwrap();
    run(
        root,
        Path::new("p"),
        "out",
        &[
            "--baseline",
            "p",
            "--baseline-resources",
            original.to_str().unwrap(),
            "--resources",
            "new.json",
            "--output-format",
            "jsonl",
        ],
        0,
    );
    let rows = lines(&fs::read(root.join("out/decisions.jsonl")).unwrap());
    assert_eq!(rows[0]["baseline"]["decision"]["set"]["score"], 700);
    assert_eq!(rows[0]["candidate"]["status"], "missing");
    assert_eq!(rows[1]["baseline"]["status"], "missing");
    assert_eq!(rows[1]["candidate"]["decision"]["set"]["score"], "high");
}

#[test]
fn csv_service_checks_changed_catalog_on_each_side() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let policy = Path::new("old");
    report_policy(root, "old", "service: borrower_records.income", None);
    fs::write(root.join("samples.CSV"), INCOME_CSV).unwrap();
    let original = resources(root, "risk");
    let cat = original.to_str().unwrap();
    run(
        root,
        policy,
        "base",
        &["--save-baseline", "--resources", cat],
        0,
    );
    for (out, field, ty) in [
        ("added", "employer", "STRING"),
        ("changed", "monthly", "STRING"),
    ] {
        let mut catalog = read(&original);
        provider(&mut catalog, "services", "borrower_records")["services"]["borrower_records"]
            ["operations"]["income"]["response"][field] =
            json!({"type":ty,"description":"New contract"});
        fs::write(root.join("new.json"), catalog.to_string()).unwrap();
        run(
            root,
            policy,
            out,
            &[
                "--baseline-run",
                "base",
                "--resources",
                "new.json",
                "--output-format",
                "jsonl",
            ],
            0,
        );
        let row = read(&root.join(out).join("decisions.jsonl"));
        assert_eq!(row["baseline"]["status"], "ok");
        assert_eq!(row["candidate"]["status"], "missing", "{row}");
        assert_eq!(row["candidate"]["reason"], "unrecorded_call");
        assert_eq!(read(&root.join(out).join("summary.json"))["denominator"], 0);
    }
    run(
        root,
        policy,
        "reverse",
        &[
            "--baseline",
            "old",
            "--baseline-resources",
            "new.json",
            "--resources",
            cat,
            "--output-format",
            "jsonl",
        ],
        0,
    );
    let row = read(&root.join("reverse/decisions.jsonl"));
    assert_eq!(row["baseline"]["status"], "missing");
    assert_eq!(row["candidate"]["status"], "ok");
    fs::write(root.join("samples.CSV"), INCOME_CSV.replace("5000", "true")).unwrap();
    let e = run(
        root,
        policy,
        "bad",
        &[
            "--baseline",
            "old",
            "--baseline-resources",
            cat,
            "--resources",
            "new.json",
        ],
        1,
    );
    assert_eq!(e["code"], "E_DATASET");
    assert_eq!(e["line"], 2);
}

#[test]
fn csv_service_checks_every_supplied_field_and_changed_operations() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let risk = example().with_file_name("risk");
    let catalog = resources(root, "risk");
    let cat = catalog.to_str().unwrap();
    fs::write(
        root.join("samples.CSV"),
        concat!(
            "id,as_of,operation,service.borrower_records.monthly,service.borrower_records.score\n",
            "a,100,credit.apply,5000,NOT_AN_INT\n"
        ),
    )
    .unwrap();
    let e = run(root, &risk, "bad", &["--resources", cat], 1);
    assert_eq!(e["column"], 5);
    assert_eq!(e["line"], 2);

    for (name, op) in [("old", "income"), ("new", "credit")] {
        report_policy(root, name, &format!("service: borrower_records.{op}"), None);
    }
    fs::write(root.join("samples.CSV"), INCOME_CSV).unwrap();
    run(root, Path::new("old"), "raw", &["--save-baseline"], 0);
    run(
        root,
        Path::new("new"),
        "projected",
        &[
            "--baseline-run",
            "raw",
            "--resources",
            cat,
            "--output-format",
            "jsonl",
        ],
        0,
    );
    let row = read(&root.join("projected/decisions.jsonl"));
    assert_eq!(row["baseline"]["status"], "ok");
    assert_eq!(row["candidate"]["status"], "missing");
    run(
        root,
        Path::new("old"),
        "base",
        &["--save-baseline", "--resources", cat],
        0,
    );
    run(
        root,
        Path::new("new"),
        "out",
        &["--baseline-run", "base", "--output-format", "jsonl"],
        0,
    );
    let row = read(&root.join("out/decisions.jsonl"));
    assert_eq!(row["baseline"]["status"], "ok");
    assert_eq!(row["candidate"]["status"], "missing");
    assert_eq!(row["candidate"]["reason"], "unrecorded_call");
}

#[test]
fn csv_number_aggregates_respect_saved_types_and_identify_type_only_changes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let policy = Path::new("p");
    let mut catalog = read(&resources(root, "risk"));
    provider(&mut catalog, "feature_sources", "loan_repayments")["feature_sources"]
        ["loan_repayments"]["fields"]["days_late"]["type"] = json!("NUMBER");
    fs::write(root.join("cat.json"), catalog.to_string()).unwrap();
    let rules = SIMPLE.replace(
        "results: {outcome: APPROVE}",
        r#"results: {outcome: APPROVE, set: {late: "${feature.max_days_late}"}}"#,
    ) + include_str!("../../../../examples/policies/risk/features/repayment.yaml");
    write_policy(
        root,
        "p",
        &rules,
        "name: example\nfields: {subject: {type: STRING, required: true}}",
    );
    fs::write(
        root.join("samples.CSV"),
        r#"id,as_of,subject,feature.max_days_late
a,1,user,5
b,2,user,5.0
c,3,user,"{""aggregate"":""MAX"",""value"":5}"
d,4,user,"{""aggregate"":""MAX"",""value"":5,""timestamp"":""occurred_at""}"
e,5,user,"{""aggregate"":""MAX"",""value"":5,""timestamp"":""occurred_at"",""input_type"":""NUMBER""}"
"#,
    )
    .unwrap();
    run(root, policy, "base", &["--save-baseline"], 0);
    run(
        root,
        policy,
        "pair",
        &[
            "--baseline-run",
            "base",
            "--resources",
            "cat.json",
            "--output-format",
            "jsonl",
        ],
        0,
    );
    let summary = read(&root.join("pair/summary.json"));
    assert_eq!(summary["denominator"], 5);
    assert_eq!(summary["numeric_type_only"], 3, "{summary}");
    assert_eq!(summary["value_changed"], 0);
    let rows = lines(&fs::read(root.join("pair/decisions.jsonl")).unwrap());
    assert_eq!(rows[0]["baseline"]["decision"]["set"]["late"], 5);
    assert_eq!(rows[0]["candidate"]["decision"]["set"]["late"], 5.0);
    run(
        root,
        policy,
        "reverse",
        &[
            "--baseline",
            "p",
            "--baseline-resources",
            "cat.json",
            "--output-format",
            "jsonl",
        ],
        0,
    );
    let summary = read(&root.join("reverse/summary.json"));
    assert_eq!(summary["denominator"], 5);
    assert_eq!(summary["changed"], 0);
}
