use std::path::Path;
fn check(path: &Path) -> usize {
    let mut count = 0;
    for entry in path.read_dir().unwrap() {
        let f = entry.unwrap().path();
        if f.is_dir() {
            count += check(&f)
        } else if f.file_name().unwrap() == "registry.yaml" {
            let root = f.parent().unwrap();
            let program = codel_compiler::compile(
                &["registry.yaml"],
                &std::fs::read_to_string(root.join("input-schema.yaml")).unwrap(),
                |path| codel_compiler::read(root, path),
            )
            .unwrap_or_else(|e| panic!("{f:?} {e}"));
            // Keep unresolved business choices visible. Lock the exact use sites,
            // and fail on any new warning or lost diagnostic.
            let mut warnings = Vec::new();
            for note in &program.warnings {
                assert_eq!(note["code"], "W_NULLABLE_FEATURE", "{f:?}: {note}");
                assert!(note["span"]["line"].as_u64().is_some_and(|line| line > 0));
                warnings.push(format!(
                    "{}{} {}",
                    note["source"].as_str().unwrap(),
                    note["field"].as_str().unwrap(),
                    note["feature"].as_str().unwrap()
                ));
            }
            warnings.sort();
            let expected = expected_warnings(root.file_name().unwrap().to_str().unwrap());
            assert_eq!(warnings, expected, "{f:?}");
            count += 1;
        }
    }
    count
}
#[test]
fn all_examples_compile() {
    assert_eq!(
        check(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples/policies")
                .as_path()
        ),
        5
    )
}

#[test]
fn inference_budget_needs_a_sum_guard_even_after_a_positive_count() {
    let base =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/policies/agent-governance");
    let compile = |guard: bool| {
        codel_compiler::compile(
            &["registry.yaml"],
            &std::fs::read_to_string(base.join("input-schema.yaml")).unwrap(),
            |name| {
                let source = codel_compiler::read(&base, name)?;
                if name == "pipelines/inference.yaml" && !guard {
                    let check = "          - feature.used_tokens != null\n";
                    assert_eq!(source.matches(check).count(), 1);
                    return Ok(source.replace(check, ""));
                }
                Ok(source)
            },
        )
        .unwrap()
    };
    let at_risk = |p: &codel_lang::Program| {
        p.warnings
            .iter()
            .filter(|w| w["causes"][0]["id"] == "used_tokens")
            .cloned()
            .collect::<Vec<_>>()
    };
    let before = at_risk(&compile(false));
    assert!(
        before
            .iter()
            .any(|w| w["feature"] == "projected_tokens"
                && w["field"] == "/pipeline/step/2/when/all/1")
    );
    assert!(before
        .iter()
        .any(|w| w["feature"] == "used_tokens" && w["field"] == "/pipeline/decision/3/when"));
    assert!(at_risk(&compile(true)).is_empty());
}

fn expected_warnings(domain: &str) -> &'static [&'static str] {
    match domain {
        "agent-governance" => &[
            "pipelines/inference.yaml/pipeline/decision/5/results/set/minimum min_tokens",
            "pipelines/inference.yaml/pipeline/decision/5/results/set/peak peak_tokens",
            "pipelines/inference.yaml/pipeline/decision/5/results/set/typical typical_tokens",
            "rules/inference.yaml/rule/0/when p95_tokens",
            "rules/inference.yaml/rule/1/when/any/0 average_tokens",
            "rules/inference.yaml/rule/1/when/any/0 token_spread",
        ],
        "fraud" => &[
            "pipelines/beneficiary-transfer.yaml/pipeline/decision/3/results/set/largest_30d largest_transfer",
            "pipelines/beneficiary-transfer.yaml/pipeline/decision/3/results/set/smallest_30d smallest_transfer",
            "pipelines/transfer.yaml/pipeline/decision/1/results/set/sent_1h_cny sent_hour",
            "pipelines/transfer.yaml/pipeline/decision/3/results/set/p95_30d_cny transfer_p95",
            "pipelines/transfer.yaml/pipeline/decision/3/results/set/stddev_30d_cny transfer_stddev",
        ],
        "risk" => &[
            "pipelines/monitor.yaml/pipeline/decision/2/results/set/median_days_late median_days_late",
            "pipelines/monitor.yaml/pipeline/decision/2/results/set/min_days_late min_days_late",
            "pipelines/renewal.yaml/pipeline/decision/3/results/set/payroll_p25_cents payroll_p25",
            "pipelines/renewal.yaml/pipeline/step/3/route/2/when/any/3 mean_pay",
            "pipelines/renewal.yaml/pipeline/step/3/route/2/when/any/3 payroll_spread",
        ],
        "security" => &[
            "pipelines/download.yaml/pipeline/decision/2/results/set/average_mb average_mb",
            "pipelines/download.yaml/pipeline/decision/2/results/set/max_mb max_mb",
            "pipelines/download.yaml/pipeline/decision/2/results/set/median_mb median_mb",
            "pipelines/download.yaml/pipeline/decision/2/results/set/min_mb min_mb",
            "pipelines/download.yaml/pipeline/decision/2/results/set/spread_mb spread_mb",
            "rules/download.yaml/rule/1/when/any/0 p95_mb",
        ],
        _ => &[],
    }
}
