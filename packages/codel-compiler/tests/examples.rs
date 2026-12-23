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
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    assert_eq!(check(&repo.join("examples/policies")), 4);
}

#[test]
fn redis_lookup_fixture_compiles() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    assert_eq!(check(&repo.join("tests/policies/redis-lookup")), 1);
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
    assert!(before
        .iter()
        .all(|w| !w["field"].as_str().unwrap().contains("/when")));
    assert!(
        before.iter().any(|w| w["feature"] == "used_tokens"
            && w["field"].as_str().unwrap().ends_with("/max_tokens")),
        "{before:?}"
    );
    assert!(at_risk(&compile(true)).is_empty());
}

fn expected_warnings(domain: &str) -> &'static [&'static str] {
    match domain {
        "agent-governance" => &[
            "pipelines/inference.yaml/pipeline/decision/5/results/set/minimum min_tokens",
            "pipelines/inference.yaml/pipeline/decision/5/results/set/peak peak_tokens",
            "pipelines/inference.yaml/pipeline/decision/5/results/set/typical typical_tokens",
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
        ],
        "security" => &[
            "pipelines/download.yaml/pipeline/decision/3/results/set/average_mb average_mb",
            "pipelines/download.yaml/pipeline/decision/3/results/set/max_mb max_mb",
            "pipelines/download.yaml/pipeline/decision/3/results/set/median_mb median_mb",
            "pipelines/download.yaml/pipeline/decision/3/results/set/min_mb min_mb",
            "pipelines/download.yaml/pipeline/decision/3/results/set/spread_mb spread_mb",
        ],
        _ => &[],
    }
}
