use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

fn cli(root: &Path, args: &[&str], ok: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_codel"))
        .current_dir(root)
        .args(["--no-daemon", "--home", "home"])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.success(), ok, "{args:?} {output:?}");
    serde_json::from_slice(if ok { &output.stdout } else { &output.stderr }).unwrap()
}

fn nested_policy() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let demo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../demo");
    fs::create_dir(tmp.path().join("sub")).unwrap();
    for name in ["input-schema.yaml", "request.json", "expected.json"] {
        fs::copy(demo.join(name), tmp.path().join(name)).unwrap();
    }
    fs::copy(
        demo.join("registry.yaml"),
        tmp.path().join("sub/registry.yaml"),
    )
    .unwrap();
    tmp
}

fn compare(root: &Path, other: &Path, extra: &[&str], ok: bool) -> Value {
    let mut args = vec![
        "verify-changes",
        "--offline",
        "--entry",
        "sub/registry.yaml",
        "--against",
        other.to_str().unwrap(),
        "--allow-file",
        "sub/registry.yaml",
        "--allow-resource",
        "pipeline.review",
    ];
    args.extend_from_slice(extra);
    cli(root, &args, ok)
}

#[test]
fn boundary_probes_find_a_counterexample_without_echoing_the_seed() {
    let a = nested_policy();
    let b = nested_policy();
    let path = b.path().join("sub/registry.yaml");
    fs::write(
        &path,
        fs::read_to_string(&path)
            .unwrap()
            .replace(">= 100", "> 100"),
    )
    .unwrap();
    let flags = [
        "--probe-boundaries",
        "request.json",
        "--deny-counterexamples",
    ];
    let report = compare(a.path(), b.path(), &flags, false);
    let probes = &report["boundary_probes"];
    assert_eq!(probes["tested"], 3);
    assert_eq!(probes["counterexamples"][0]["value"], 100);
    assert_eq!(probes["counterexamples"][0]["field"], "amount");
    assert_eq!(probes["counterexamples"][0]["before"], "REVIEW");
    assert_eq!(probes["counterexamples"][0]["after"], "APPROVE");
    assert!(probes.get("facts").is_none());
    let unchanged = compare(a.path(), a.path(), &flags, true);
    assert_eq!(unchanged["boundary_probes"]["counterexamples"], json!([]));
}

#[test]
fn protect_the_fixture_actually_used_by_test() {
    let a = nested_policy();
    let b = nested_policy();
    let fixture = "sub/fixtures.json";
    let mut suite = json!({"as_of":100,"calls":[],"responses":{},"cases":[
        {"name":"low","calls":[],"facts":{"amount":5},"expected":{"outcome":"APPROVE"}}
    ]});
    fs::write(a.path().join(fixture), suite.to_string()).unwrap();
    fs::write(b.path().join(fixture), suite.to_string()).unwrap();
    let compare_fixture = |ok| compare(a.path(), b.path(), &[], ok)["protected_changes"].clone();
    assert_eq!(compare_fixture(true), json!([]));
    suite["cases"] = json!([]);
    fs::write(b.path().join(fixture), suite.to_string()).unwrap();
    let test = ["test", "--offline", "--entry", "sub/registry.yaml"];
    assert_eq!(cli(a.path(), &test, true)["cases"], 2);
    assert_eq!(cli(b.path(), &test, true)["cases"], 1);
    assert_eq!(compare_fixture(false), json!([fixture]));
    fs::remove_file(b.path().join(fixture)).unwrap();
    assert_eq!(compare_fixture(false), json!([fixture]));
    assert_eq!(
        compare(b.path(), a.path(), &[], false)["protected_changes"],
        json!([fixture])
    );
}

#[test]
fn explicit_inputs_must_exist_and_stay_inside_each_policy() {
    let a = nested_policy();
    let b = nested_policy();
    let extra = [
        "--protect-file",
        "sub/request.json",
        "--protect-file",
        "sub/suite.json",
    ];
    for p in [a.path(), b.path()] {
        fs::write(p.join("sub/request.json"), "{}").unwrap();
        fs::write(p.join("sub/suite.json"), "{}").unwrap();
    }
    compare(a.path(), b.path(), &extra, true);
    fs::write(b.path().join("sub/suite.json"), "{ }").unwrap();
    let bad = compare(a.path(), b.path(), &extra, false);
    assert_eq!(bad["protected_changes"], json!(["sub/suite.json"]));
    for path in [
        "sub/missing.json",
        "sub/../request.json",
        "sub/C:request.json",
        r"sub\..\request.json",
        a.path().join("request.json").to_str().unwrap(),
    ] {
        let err = compare(a.path(), b.path(), &["--protect-file", path], false);
        assert!(err.to_string().contains("protected"), "{err}");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(a.path(), b.path().join("link")).unwrap();
        let err = compare(
            a.path(),
            b.path(),
            &["--protect-file", "link/request.json"],
            false,
        );
        assert!(err.to_string().contains("symlink"), "{err}");
        std::os::unix::fs::symlink(
            a.path().join("request.json"),
            b.path().join("sub/fixtures.json"),
        )
        .unwrap();
        let err = compare(a.path(), b.path(), &[], false);
        assert!(err.to_string().contains("symlink"), "{err}");
    }
}

#[test]
fn catalog_gate_distinguishes_field_names_from_metadata() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path();
    let snapshot = |name: &str, field: &str| {
        let source = p.join("bindings.yaml");
        fs::write(
            &source,
            format!(
                r#"
provider:
  - id: db
    type: sql
    driver: sqlite
    url: "sqlite://local.sqlite"
    feature_sources:
      profiles:
        lookup: {{keys: [subject]}}
        fields:
          subject: STRING
          {field}
"#
            ),
        )
        .unwrap();
        let catalog = codel::Bindings::from_file(&source).unwrap().catalog();
        fs::write(p.join(name), serde_json::to_vec(&catalog).unwrap()).unwrap();
    };
    let gate = |old, new, ok| cli(p, &["catalog", "diff", old, new, "--gate"], ok);
    snapshot("empty.json", "");
    for field in ["annotation", "description", "read_only", "capabilities"] {
        snapshot("base.json", &format!("{field}: STRING"));
        let removed = gate("base.json", "empty.json", false);
        assert_eq!(removed["requires_review"], true);
        assert_eq!(
            removed["changes"][0]["path"],
            format!("/feature_sources/profiles/fields/{field}")
        );
        assert_eq!(removed["changes"][0]["classification"], "breaking");
        let added = gate("empty.json", "base.json", true);
        assert_eq!(added["changes"][0]["classification"], "additive");
    }
    snapshot("base.json", "description: STRING");
    snapshot(
        "docs.json",
        "description: {type: STRING, description: Notes}",
    );
    for (old, new) in [("base.json", "docs.json"), ("docs.json", "base.json")] {
        let docs = gate(old, new, true);
        assert_eq!(docs["requires_review"], false);
        assert_eq!(
            docs["changes"][0]["path"],
            "/feature_sources/profiles/fields/description/description"
        );
        assert_eq!(docs["changes"][0]["classification"], "documentation");
    }
}

#[test]
fn service_parameter_named_description_is_a_contract_change() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path();
    for (name, path, params) in [
        ("before.json", "/search", json!({})),
        (
            "after.json",
            "/search/{description}",
            json!({"description":{"type":"STRING","description":"Product label"}}),
        ),
    ] {
        let bindings = json!({"provider":[{"type":"http","id":"api","url":"https://example.invalid",
        "services":{"products":{"description":"Products","operations":{"search":{
            "method":"GET","path":path,"description":"Search","params":params,
            "response":{"active":{"type":"BOOLEAN","description":"Status"}}
        }}}}}]});
        let catalog = codel::Bindings::from_value(&bindings).unwrap().catalog();
        fs::write(p.join(name), serde_json::to_vec(&catalog).unwrap()).unwrap();
    }
    let report = cli(
        p,
        &["catalog", "diff", "before.json", "after.json", "--gate"],
        false,
    );
    assert_eq!(report["changes"][0]["classification"], "breaking");
    assert_eq!(
        report["changes"][0]["path"],
        "/services/products/operations/search/params/description"
    );
}
