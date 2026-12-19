// Frozen verbatim from tests/bindings/numeric at each named Git tag.
// The product version does not determine a policy's language version.
use codel_compiler::compile;
use codel_lang::{Program, Result};

const FIRST: (&str, &str) = (
    include_str!("releases/v0.1.0/registry.yaml"),
    include_str!("releases/v0.1.0/input-schema.yaml"),
);
const SECOND: (&str, &str) = (
    include_str!("releases/v0.1.1/registry.yaml"),
    include_str!("releases/v0.1.1/input-schema.yaml"),
);

fn loaded((registry, input): (&str, &str)) -> Result<Program> {
    compile(&["registry.yaml"], input, |_| Ok(registry.into()))
}

#[test]
fn historical_language_is_rejected_before_resource_and_input_checks() {
    let e = loaded(FIRST).err().unwrap();
    assert_eq!(e.operation, "validate");
    assert_eq!(e.code, "E_INVALID_VERSION");
    assert_eq!(e.source, "registry.yaml");
    assert_eq!(e.field, "/codel");
    assert_eq!(e.span.unwrap().line, 1);
    assert!(e.message.contains("0.2") && e.message.contains("migrat"));

    // A version-only edit cannot make lowercase enums valid.
    let renamed = FIRST.0.replace("0.2", "0.1");
    let e = loaded((&renamed, SECOND.1)).err().unwrap();
    assert_eq!(e.operation, "validate");
    assert_eq!(e.code, "E_INVALID_STRUCTURE");
    assert_eq!(e.source, "registry.yaml");
    let e = loaded((SECOND.0, FIRST.1)).err().unwrap();
    assert_eq!(e.operation, "validate");
    assert_eq!(e.source, "input-schema");
}

#[test]
fn second_release_compiles_verbatim_and_never_falls_back_for_unknown_versions() {
    let p = loaded(SECOND).unwrap();
    assert_eq!(p.language, "0.1");
    assert_eq!(
        p.resources["pipeline"]["quote"]["decision"][0]["results"]["outcome"],
        "APPROVE"
    );
    for version in ["0.2", "0.3", "1.0", "0.1.1"] {
        let registry = SECOND.0.replace("0.1", version);
        let e = loaded((&registry, SECOND.1)).err().unwrap();
        assert_eq!(e.operation, "validate");
        assert_eq!(e.code, "E_INVALID_VERSION");
        assert_eq!(e.field, "/codel");
    }
}

#[test]
fn published_rule_ids_keep_their_topics_and_diagnostic_references() {
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spec/0.1");
    let read = |file: &str| std::fs::read_to_string(base.join(file)).unwrap();
    let index = read("rules.md");
    assert!(read("../README.md").contains("(0.1/rules.md)"));
    let diagnostics = read("errors.md") + &read("import.md");
    let ids = [
        ("R001", "overall.md", "E_INVALID_VERSION"),
        ("R002", "import.md", "E_IMPORT_REQUIRED"),
        ("R003", "context.md", "E_INVALID_REF"),
        ("R004", "feature.md", "E_BINDING"),
        ("R005", "feature.md", "W_NULLABLE_FEATURE"),
        ("R006", "pipeline.md", "E_BINDING"),
        ("R007", "state.md", "E_STATE_COMMIT"),
        ("R008", "action.md", "E_TYPE"),
    ];
    for (id, topic, code) in ids {
        let marker = format!("| `{id}` |");
        let rows: Vec<_> = index
            .lines()
            .filter(|line| line.starts_with(&marker))
            .collect();
        assert_eq!(rows.len(), 1, "missing or reused rule {id}");
        let row = rows[0];
        assert!(row.contains(&format!("]({topic}#")), "{row}");
        assert!(row.ends_with(&format!("| `{code}` |")), "{row}");
        assert!(
            diagnostics.contains(&format!("`{code}`")),
            "undocumented diagnostic on {id}"
        );
    }
}

#[test]
fn retired_ids_cannot_be_selected_as_a_supported_version() {
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spec");
    let manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(base.join("versions.json")).unwrap())
            .unwrap();
    let retired = manifest["retired"].as_array().unwrap();
    assert!(retired.iter().any(|id| id == "0.2"));
    for v in retired {
        let id = v.as_str().unwrap();
        assert_ne!(v, &manifest["latest_supported"]);
        assert!(manifest["versions"].get(id).is_none());
        let registry = SECOND.0.replace("0.1", id);
        assert_eq!(
            loaded((&registry, SECOND.1)).err().unwrap().code,
            "E_INVALID_VERSION"
        );
    }
}

#[test]
fn explicit_expression_declarations_keep_the_same_normalized_definition() {
    let policy = |selectors: &str| {
        format!(
            "{}---\nfeature: [{{id: total, {selectors}expression: facts.amount * 2}}]\n",
            SECOND.0
        )
    };
    let current = loaded((&policy(""), SECOND.1)).unwrap();
    for selectors in [
        "type: EXPRESSION, ",
        "type: EXPRESSION, method: EXPRESSION, ",
    ] {
        let p = loaded((&policy(selectors), SECOND.1)).unwrap();
        assert_eq!(
            p.resources["feature"]["total"],
            current.resources["feature"]["total"]
        );
        let warning = p
            .warnings
            .iter()
            .find(|w| w["code"] == "deprecated_expression_feature")
            .unwrap();
        assert_eq!(warning["field"], "/feature/0");
        assert_eq!(warning["span"]["document"], 2);
        assert_eq!(
            warning["suggestion"],
            serde_json::json!({"id":"total","expression":"facts.amount * 2"})
        );
    }
}
