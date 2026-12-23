use codel_compiler::{compile, decode, input, label, resolve, validate, Graph};
use codel_lang::{json, Result};
use std::cell::Cell;

const ROOT: &str = r#"codel: "0.1"
import: {pipelines: [main.yaml]}
registry: [{when: "true", pipeline: main}]
"#;
const PIPE: &str = r#"pipeline:
  id: main
  name: "Default decision"
  decision: [{default: true, results: {outcome: REVIEW}}]
"#;
const INPUT: &str = "name: request\nfields: {amount: {type: INTEGER, required: true}}";

fn graph(root: &str, child: &str) -> Result<Graph> {
    resolve(&["registry.yaml"], |path| match path {
        "registry.yaml" => Ok(root.to_owned()),
        "main.yaml" => Ok(child.to_owned()),
        _ => panic!("unexpected read of {path}"),
    })
}

#[test]
fn yaml_distinguishes_quoted_scalars_and_plain_decimals() {
    let docs =
        decode(r#"[NO, on, 2026-12-15, "012", "true", 'null', true, false, null, -0, 1.0, 2e2]"#)
            .unwrap();
    assert_eq!(
        docs[0],
        json!([
            "NO",
            "on",
            "2026-12-15",
            "012",
            "true",
            "null",
            true,
            false,
            null,
            0,
            1.0,
            200.0
        ])
    );
    assert!(docs[0][9].is_i64());
    assert!(docs[0][10].is_f64() && docs[0][11].is_f64());
}

#[test]
fn ambiguous_yaml_is_rejected_before_schema_validation() {
    for source in [
        "id: a\n'id': b",
        "flag:",
        "{true: 1}",
        "x: &a 1\ny: *a",
        "x: !!str 12",
        "<<: {a: 2}",
        "%YAML 1.2\n---\nx: 0",
        "x: 01",
        "x: -01",
        "x: .NaN",
        "x: -.INF",
        "x: 1e999",
    ] {
        let error = decode(source).unwrap_err();
        assert_eq!(error.operation, "validate", "{source}");
        assert_eq!(error.code, "E_INVALID_STRUCTURE", "{source}");
    }
}

#[test]
fn source_limit_counts_original_bytes_including_comments() {
    let mut doc = String::from("x: 0\n#");
    doc.push_str(&"a".repeat((1 << 20) - doc.len()));
    assert_eq!(decode(&doc).unwrap(), [json!({"x":0})]);
    doc.push('a');
    assert_eq!(decode(&doc).unwrap_err().code, "E_IMPORT_LIMIT");
}

#[test]
fn input_schema_has_a_total_field_limit() {
    let schema = |count| {
        let mut s = String::from("name: sample\nfields:\n");
        for n in 0..count {
            s.push_str(&format!("  f{n}: {{type: STRING, required: false}}\n"));
        }
        s
    };
    input(&schema(1024)).unwrap();
    assert_eq!(
        input(&schema(1025)).unwrap_err().code,
        "E_INVALID_STRUCTURE"
    );
}

#[test]
fn input_contract_error_identifies_the_schema() {
    let error = compile(
        &["registry.yaml"],
        &INPUT.replace("INTEGER", "INT"),
        |path| Ok(if path == "registry.yaml" { ROOT } else { PIPE }.to_owned()),
    )
    .unwrap_err();
    assert_eq!(error.source, "input-schema");
    assert_eq!(error.operation, "validate");
    assert!(error.field.starts_with("/fields/amount"), "{error}");
}

#[test]
fn registry_and_language_declaration_must_be_paired_in_each_document() {
    for src in [
        ROOT.replace("codel: \"0.1\"\n", ""),
        ROOT.replace("\"0.1\"", "0.1"),
        format!("{ROOT}---\ncodel: \"0.1\"\n{PIPE}"),
    ] {
        assert_eq!(validate(&src).unwrap_err().code, "E_INVALID_VERSION");
    }
    assert_eq!(validate(&format!("{ROOT}---\n{PIPE}")).unwrap().len(), 2);
}

#[test]
fn import_header_requires_resources_and_must_come_first() {
    let header = "import: {pipelines: [main.yaml]}\n";
    validate(&format!("{header}---\n{PIPE}")).unwrap();
    assert_eq!(validate(header).unwrap_err().code, "E_INVALID_STRUCTURE");
    assert_eq!(
        validate(&format!("{PIPE}---\n{header}")).unwrap_err().code,
        "E_INVALID_IMPORT"
    );
}

#[test]
fn resources_require_ids_and_allow_optional_display_metadata() {
    for (kind, body) in [
        ("pipeline", "decision: [{default: true, results: {outcome: PASS}}]"),
        ("rule", "when: 'true'"),
        ("ruleset", "mode: VETO, rules: [check]"),
        ("table", "inputs: [facts.amount], outputs: [signal], rows: [['> 1', REVIEW]], default: {signal: PASS}"),
        ("feature", "expression: '1'"),
        ("feature", "type: EXPRESSION, expression: '1'"),
        ("feature_group", "from: events, source: {where: amount == facts.amount}, feature: [{id: hits, aggregate: {method: COUNT}}]"),
        ("state", "from: data, key: facts.amount, value_type: INTEGER"),
    ] {
        let source = |header: &str| {
            let item = format!("{{{header}, {body}}}");
            if matches!(kind, "pipeline" | "rule" | "ruleset" | "table") {
                format!("{kind}: {item}")
            } else {
                format!("{kind}: [{item}]")
            }
        };
        for header in ["id: item", "id: item, name: 风险", "id: item, description: Details", "id: item, name: 风险, description: Details"] {
            validate(&source(header)).unwrap_or_else(|e| panic!("{kind}: {e}"));
        }
        for header in ["name: item", "id: item, name: ' '", "id: item, description: 3", "id: item, feature_key: item"] {
            assert!(validate(&source(header)).is_err(), "{kind}: {header}");
        }
    }
}

#[test]
fn duplicate_display_names_are_allowed_and_never_resolve_as_ids() {
    let src = r#"codel: "0.1"
registry: [{when: "true", pipeline: main}]
feature:
  - {id: base, name: label, expression: "1"}
  - {id: total, name: label, dependencies: [base], expression: "feature.base + 1"}
pipeline:
  id: main
  step: [{id: run, rule: check, next: end}]
  decision: [{default: true, results: {outcome: PASS}}]
rule:
  id: check
  when: feature.total > 0
"#;
    let build = |src: &str| compile(&["registry.yaml"], INPUT, |_| Ok(src.to_owned()));
    build(src).unwrap();
    assert!(build(&src.replace("feature.total", "feature.label")).is_err());
    assert!(build(&src.replace("[base]", "[label]")).is_err());
    let duplicate = src.replace("id: total, name: label", "id: base, name: another");
    assert_eq!(build(&duplicate).err().unwrap().code, "E_DUPLICATE_ID");
}

#[test]
fn group_ids_are_unique_across_files() {
    let src =
        format!("{ROOT}{PIPE}").replace("pipelines: [main.yaml]", "features: [a.yaml, b.yaml]");
    let build = |second: &str| {
        resolve(&["registry.yaml"], |path| {
            if path == "registry.yaml" {
                return Ok(src.clone());
            }
            let (id, member) = if path == "a.yaml" {
                ("group_a", "first")
            } else {
                (second, "second")
            };
            Ok(format!("feature_group:\n  - id: {id}\n    name: Shared\n    from: events\n    source: {{where: amount == facts.amount}}\n    feature: [{{id: {member}, aggregate: {{method: COUNT}}}}]\n"))
        })
    };
    build("group_b").unwrap();
    let duplicate = build("group_a").err().unwrap();
    assert_eq!(duplicate.code, "E_DUPLICATE_ID");
    assert_eq!(duplicate.field, "/feature_group/0/id");
}

#[test]
fn direct_resources_reject_legacy_declarations_and_imports() {
    for (kind, options) in [
        ("model", "params: {x: facts.amount}, fields: {risk: NUMBER}"),
        (
            "graph",
            "start: facts.amount, relation: links, target: blocked, hops: 2",
        ),
        ("list", "match_type: EXACT"),
    ] {
        assert!(validate(&format!("{kind}: [{{id: first, from: data, {options}}}]")).is_err());
        assert!(validate(&format!("import: {{{kind}s: [other.yaml]}}\n{PIPE}")).is_err());
    }
    let model = PIPE.replace(
        "  decision:",
        r#"  step: [{id: score, model: risk, params: {x: "${facts.amount}"}, next: end}]
  decision:"#,
    );
    validate(&model).unwrap();
    for field in [
        "revision: v1",
        "path: /v1/predict",
        "url: https://example.invalid",
        "fields: {score: NUMBER}",
        "from: m",
        "graph: m",
    ] {
        assert!(validate(&model.replace("model: risk", &format!("model: risk, {field}"))).is_err());
    }
}
#[test]
fn state_sequences_resolve_and_reject_legacy_resources() {
    let (kind, options) = ("state", "key: facts.amount, value_type: INTEGER");
    {
        let item = format!("{{id: first, from: data, {options}}}");
        let second = item.replace("first", "second");
        let src = format!("{PIPE}{kind}: [{item}, {second}]\n");
        let resolved = graph(ROOT, &src).unwrap();
        for name in ["first", "second"] {
            assert_eq!(resolved.program.get(kind, name).unwrap()["id"], name);
        }
        let duplicate = graph(ROOT, &src.replace("second", "first")).err().unwrap();
        assert_eq!(duplicate.code, "E_DUPLICATE_ID");
        assert_eq!(duplicate.field, format!("/{kind}/1"));
        for bad in [
            format!("{kind}: {item}"),
            format!("{kind}s: {item}"),
            format!("{kind}: []"),
            format!("{kind}s: [{item}]"),
        ] {
            assert!(validate(&bad).is_err(), "{bad}");
        }
    }
    assert!(validate("content: {id: scan, source: facts.text, detector: tags}").is_err());
    assert!(validate(&format!("import: {{contents: [scan.yaml]}}\n{PIPE}")).is_err());
}

#[test]
fn declarations_require_singular_keys() {
    for (key, doc) in [
        ("step", "pipeline: {id: p, step: [{id: check, rule: r, next: end}], decision: [{default: true, results: {outcome: PASS}}]}"),
        ("route", "pipeline: {id: p, step: [{id: check, route: [{default: true, next: end}]}], decision: [{default: true, results: {outcome: PASS}}]}"),
    ] {
        validate(doc).unwrap();
        let old = doc.replace(&format!("{key}:"), &format!("{key}s:"));
        assert!(validate(&old).is_err(), "{old}");
    }
}

#[test]
fn direct_service_calls_reject_declarations_and_policy_transport_fields() {
    let root = r#"codel: "0.1"
registry: [{when: "true", pipeline: main}]
pipeline:
  id: main
  name: Stock check
  step:
    - {id: check, service: catalog.stock, next: reserve}
    - {id: reserve, service: orders.create, next: end}
  decision: [{default: true, results: {outcome: PASS}}]
"#;
    let program = compile(&["registry.yaml"], INPUT, |_| Ok(root.into())).unwrap();
    assert_eq!(program.all("service").count(), 2);
    for old in [
        "import: {services: [inventory.yaml]}",
        "service: [{id: catalog, from: catalog, operation: [{id: stock}]}]",
    ] {
        assert!(validate(&format!("{old}\n{root}")).is_err());
    }
    for option in [
        "read_only: true",
        "response: {}",
        "fallback: 0",
        "on_error: NULL",
        "method: GET",
        "from: catalog",
    ] {
        assert!(
            validate(&root.replace("catalog.stock", &format!("catalog.stock, {option}"))).is_err()
        );
    }
    assert!(validate("features: [{id: old, expression: '1'}]").is_err());
    assert!(validate("feature_groups: [{id: old, source: {from: events, where: id == facts.id}, feature: [{id: total, from: total, aggregate: {method: COUNT}}]}]").is_err());
}

#[test]
fn invalid_source_labels_never_reach_the_loader() {
    assert!(label(&format!("{}.yml", "x".repeat(252))));
    for path in [
        "../main.yaml",
        "a//b.cdl",
        "a/./b.yaml",
        "/root.yaml",
        "a\\b.yml",
        "main.json",
        &format!("{}.yml", "x".repeat(253)),
    ] {
        let error = resolve(&[path], |_| panic!("invalid path was loaded"))
            .err()
            .unwrap();
        assert_eq!(error.code, "E_INVALID_IMPORT", "{path}");
        assert_eq!(error.operation, "resolve");
    }
}

#[test]
fn imported_document_reports_its_origin_and_import_chain() {
    let error = graph(ROOT, &PIPE.replace("  name:", "  typo: 1\n  name:"))
        .err()
        .unwrap();
    assert_eq!(error.code, "E_UNKNOWN_FIELD");
    assert_eq!(error.operation, "validate");
    assert_eq!(error.source, "main.yaml");
    assert_eq!(error.field, "/pipeline");
    assert!(error.message.contains("registry.yaml"));
}

#[test]
fn imports_require_the_declared_resource_kind_and_cannot_supply_a_registry() {
    let wrong = graph(&ROOT.replace("pipelines:", "rules:"), PIPE)
        .err()
        .unwrap();
    assert_eq!(wrong.code, "E_IMPORT_KIND");
    assert_eq!(wrong.operation, "resolve");
    assert_eq!(graph(ROOT, ROOT).err().unwrap().code, "E_INVALID_IMPORT");
}

#[test]
fn shared_import_is_loaded_once_but_duplicate_entry_labels_are_errors() {
    let reads = Cell::new(0);
    let load = |path: &str| {
        if path == "registry.yaml" {
            return Ok(ROOT.to_owned());
        }
        assert_eq!(path, "main.yaml");
        reads.set(reads.get() + 1);
        Ok(PIPE.to_owned())
    };
    let result = resolve(&["registry.yaml", "main.yaml"], load).unwrap();
    assert_eq!(result.files.len(), 2);
    assert_eq!(reads.get(), 1);
    let duplicate = resolve(&["registry.yaml", "registry.yaml"], load)
        .err()
        .unwrap();
    assert_eq!(duplicate.code, "E_DUPLICATE_SOURCE");
}

#[test]
fn duplicate_resource_ids_are_not_silently_overwritten() {
    let error = graph(ROOT, &format!("{PIPE}---\n{PIPE}")).err().unwrap();
    assert_eq!(error.code, "E_DUPLICATE_ID");
    assert_eq!(error.source, "main.yaml");
}

#[test]
fn active_import_depth_counts_the_registry_as_level_one() {
    let chain = |depth: usize, entries: &[&str]| {
        resolve(entries, |path| {
            if path == "registry.yaml" {
                return Ok(ROOT.replace("main.yaml", "2.yaml"));
            }
            let i: usize = path.strip_suffix(".yaml").unwrap().parse().unwrap();
            let header = if i < depth {
                format!("import: {{pipelines: [{}.yaml]}}\n", i + 1)
            } else {
                String::new()
            };
            let pipeline = if i == 2 {
                PIPE.to_owned()
            } else {
                PIPE.replace("id: main", &format!("id: p{i}"))
            };
            Ok(header + &pipeline)
        })
    };
    for entries in [
        &["registry.yaml"][..],
        &["17.yaml", "registry.yaml"],
        &["registry.yaml", "17.yaml"],
    ] {
        assert_eq!(chain(32, entries).unwrap().files.len(), 32);
        assert_eq!(chain(33, entries).err().unwrap().code, "E_IMPORT_LIMIT");
    }
}

#[test]
fn revision_covers_raw_import_and_input_bytes() {
    let revision = |pipe: &str, contract: &str| {
        compile(&["registry.yaml"], contract, |path| {
            Ok(if path == "registry.yaml" { ROOT } else { pipe }.to_owned())
        })
        .unwrap()
        .revision
    };
    let original = revision(PIPE, INPUT);
    assert_eq!(original, revision(PIPE, INPUT));
    assert_ne!(original, revision(&format!("# revised\n{PIPE}"), INPUT));
    assert_ne!(original, revision(PIPE, &format!("{INPUT}\n")));
}

#[test]
fn registry_rejects_non_fact_paths_even_after_an_unconditional_route() {
    let policy = include_str!("../../../tests/policies/case-review/registry.yaml");
    let schema = include_str!("../../../tests/policies/case-review/input-schema.yaml");
    for path in [
        "state.attempts.found",
        "feature.score",
        "service.check.ok",
        "model.rating",
        "content.text",
        "graph.link",
        "vars.x",
        "results.step.signal",
        "list.blocked",
    ] {
        for (i, first) in ["", "  - {when: \"true\", pipeline: review_case}\n"]
            .iter()
            .enumerate()
        {
            let doc = policy.replace(
                "  - when: facts.operation == \"case.review\"",
                &format!("{first}  - when: {path}"),
            );
            let e = compile(&["entry.yaml"], schema, |_| Ok(doc.clone())).unwrap_err();
            assert_eq!(e.code, "E_INVALID_REF", "{path}: {e}");
            assert_eq!(e.operation, "compile");
            assert_eq!(e.source, "entry.yaml");
            assert_eq!(e.field, format!("/registry/{i}/when"));
        }
    }
}

#[test]
fn cached_registry_cannot_be_imported_in_either_entry_order() {
    let a = format!(
        "{}---\n{PIPE}",
        ROOT.replace("import: {pipelines: [main.yaml]}\n", "")
    );
    let b = format!(
        "import: {{pipelines: [a.yaml]}}\n{}",
        PIPE.replace("id: main", "id: other")
    );
    for entries in [["a.yaml", "b.yaml"], ["b.yaml", "a.yaml"]] {
        let e = resolve(&entries, |s| {
            Ok(if s == "a.yaml" { a.clone() } else { b.clone() })
        })
        .err()
        .unwrap();
        assert_eq!(e.code, "E_INVALID_IMPORT");
        assert_eq!(e.operation, "resolve");
    }
}

#[test]
fn integer_limits_apply_to_nested_configuration_values() {
    for n in [
        "9007199254740992",
        "-9007199254740992",
        "18446744073709551615",
    ] {
        for src in [
            format!("fallback: {{score: {n}}}"),
            format!("params: {{ids: [1, {n}]}}"),
        ] {
            assert_eq!(decode(&src).unwrap_err().code, "E_INVALID_STRUCTURE");
        }
    }
    decode("[9007199254740991, -9007199254740991, 1e20, \"9007199254740992\"]").unwrap();
}

#[test]
fn quoted_percent_continuations_are_not_yaml_directives() {
    assert_eq!(
        decode("\"rate\n% per day\"").unwrap(),
        [json!("rate % per day")]
    );
    assert_eq!(
        decode("%TAG !x! tag:example.org,2026:\n---\nx: 1")
            .unwrap_err()
            .code,
        "E_INVALID_STRUCTURE"
    );
}

#[test]
fn transport_and_provider_settings_are_rejected_in_source() {
    for valid in [
        "feature: [{id: x, from: x, lookup: {where: id == 'k'}}]",
        "feature: [{id: x, from: profiles, lookup: {where: id == 1}}]",
        "state: [{id: x, from: x, key: facts.id, value_type: INTEGER}]",
        "action: [{id: x, params: {count: INTEGER}}]",
        "feature_group: [{id: x, from: events, source: {where: k == 'a'}, feature: [{id: n, aggregate: {method: COUNT}}]}]",
    ] {
        validate(valid).unwrap_or_else(|e| panic!("{valid}: {e}"));
        assert!(validate(&valid.replacen("id: x", "id: x, provider: raw", 1)).is_err());
        if let Some((prefix, rest)) = valid.split_once(", from: ") {
            let suffix = &rest[rest.find([',', '}']).unwrap()..];
            assert!(validate(&format!("{prefix}{suffix}")).is_err(), "{valid}");
        }
    }
    for field in ["cache_ttl: 30", "reload_interval: 60"] {
        assert!(validate(&format!("list: [{{id: x, from: x, {field}}}]")).is_err());
    }
    for member in [
        "method: GET",
        "path: /",
        "request_body: data",
        "query_params: [id]",
        "timeout_ms: 1",
        "response: {mapping: {ok: status}}",
    ] {
        assert!(validate(&format!(
            "pipeline: {{id: p, step: [{{id: call, service: api.read, {member}, next: end}}], decision: [{{default: true, results: {{outcome: PASS}}}}]}}"
        ))
        .is_err());
    }
    for selector in [
        "method: GET, key: foo",
        "method: HGET, key: k, field: risk",
        "table: profiles, query_key: {id: 1}",
        "from: main.profiles, where: id == 1",
    ] {
        assert!(
            validate(&format!(
                "feature: [{{id: x, from: x, lookup: {{{selector}}}}}]"
            ))
            .is_err(),
            "{selector}"
        );
    }
}

#[test]
fn asset_names_are_static_and_local_expressions_and_members_have_no_source() {
    validate("pipeline: {id: p, decision: [{default: true, results: {outcome: REVIEW, actions: [{action: review, to: ops.review}]}}]}").unwrap();
    assert!(validate("action: [{id: review, to: ops.review, params: {a: INTEGER}}]").is_err());
    for doc in [
        "feature: [{id: v, from: customers, expression: '1'}]",
        "feature: [{id: v, aggregate: {from: events, where: k == 'a', method: COUNT}}]",
        "feature_group: [{id: g, from: events, source: {where: k == 'a'}, feature: [{id: v, from: other, aggregate: {method: COUNT}}]}]",
        "list: [{id: x, from: '${facts.source}'}]",
        "list: [{id: x, from: 'a..b'}]",
        "action: [{id: review, to: '${facts.team}'}]",
        "action: [{id: review, from: queue}]",
        "action: [{id: review, to: [a, b]}]",
    ] {
        assert!(validate(doc).is_err(), "{doc}");
    }
}

#[test]
fn yaml_punctuation_repairs_are_reversible_and_local() {
    use codel_compiler::quote_yaml_conflicts;
    assert_eq!(
        quote_yaml_conflicts("name: '!urgent'").as_deref(),
        Some("name: \"!urgent\"")
    );
    for (src, expected) in [
        (
            "rows: [[>= 700, *, REVIEW]]",
            json!({"rows":[[">= 700","*", "REVIEW"]]}),
        ),
        (
            "rows:\n  -\n    - != null\n    - > 20\n    - *",
            json!({"rows":[["!= null","> 20","*"]]}),
        ),
        ("name: @team # row", json!({"name":"@team"})),
        (
            "when: {all: [subset(facts.a, facts.b), facts.ok]}",
            json!({"when":{"all":["subset(facts.a, facts.b)","facts.ok"]}}),
        ),
        (
            "description: |-\n  name: @literal\nname: @demo",
            json!({"description":"name: @literal","name":"@demo"}),
        ),
        (
            "name: @demo\nrows: [['>= 750', *]]",
            json!({"name":"@demo","rows":[[">= 750","*"]]}),
        ),
        (
            r#"when:
  all:
    - facts.label == "Plan: one"
    - facts.ok"#,
            json!({"when":{"all":[r#"facts.label == "Plan: one""#,"facts.ok"]}}),
        ),
        ("name: %rate", json!({"name":"%rate"})),
        ("description: 风险: 高", json!({"description":"风险: 高"})),
        (
            "when: !exists(facts.flag)",
            json!({"when":"!exists(facts.flag)"}),
        ),
        (
            r#"when: facts.label == "Plan #1" # test"#,
            json!({"when":r#"facts.label == "Plan #1""#}),
        ),
        (
            r#"when: facts.label == "Plan: \\daily""#,
            json!({"when":r#"facts.label == "Plan: \\daily""#}),
        ),
        (
            "set: {vars.amount: ${facts.amount}}",
            json!({"set":{"vars.amount":"${facts.amount}"}}),
        ),
        (
            r#"when: {all: [facts.id in [1, 2], facts.ok]}"#,
            json!({"when":{"all":["facts.id in [1, 2]","facts.ok"]}}),
        ),
    ] {
        let error = decode(src).unwrap_err();
        assert!(error.message.contains("double quotes"), "{src} {error:?}");
        let fixed = quote_yaml_conflicts(src).unwrap();
        assert_eq!(decode(&fixed).unwrap(), [expected], "{src} -> {fixed}");
        assert!(quote_yaml_conflicts(&fixed).is_none(), "{fixed}");
    }
    for src in [
        "name: Alpha # note",
        "when: {any: [facts.id == 1, facts.id == 2]}",
        "url: https://example.org/x#fragment",
        "when: facts.amount >= 10 # minimum",
        "when: facts.amount != -3",
        "active: true\nnone: null\nratio: -0.5",
        "text: |-\n  name: @demo\n  when: !facts.x",
        "text: >-\n  @team",
        "x: &a 1\ny: *a",
        "x: !!str 1",
        "x: *unknown",
        "name: # note",
        "k: 1\nk: 2",
    ] {
        assert_eq!(quote_yaml_conflicts(src), None, "{src}");
    }
}

#[test]
fn matrix_headers_determine_row_positions_and_default_variables() {
    let table = r#"table:
  id: limits
  inputs: [facts.amount]
  outputs: [vars.limit, signal]
  rows:
    - ["> 1", 20, APPROVE]
    - ["== 1", {skip: true}, REVIEW]
  default: {vars.limit: 0}
"#;
    validate(table).unwrap();
    for (from, to) in [
        ("inputs: [facts.amount]", "inputs: []"),
        ("outputs: [vars.limit, signal]", "outputs: []"),
        ("vars.limit, signal", "vars.limit, vars.limit"),
        ("vars.limit, signal", "vars.a.b, signal"),
        ("vars.limit, signal", "signal, signal"),
        ("vars.limit, signal", "vars.limit, outcome"),
        ("20, APPROVE", "20"),
        ("20, APPROVE", "20, APPROVE, 0"),
        ("20, APPROVE", "20, REJECT"),
        ("20, APPROVE", "20, {skip: true}"),
        ("20, APPROVE", "null, APPROVE"),
        ("skip: true", "skip: false"),
        ("skip: true", "skip: true, extra: 1"),
        ("\"== 1\"", "1"),
        ("\"== 1\"", "{skip: true}"),
        ("{vars.limit: 0}", "{}"),
        ("{vars.limit: 0}", "{vars.other: 0}"),
        ("{vars.limit: 0}", "{vars.limit: {skip: true}}"),
        ("{vars.limit: 0}", "{signal: REJECT}"),
        ("default: {vars.limit: 0}", ""),
        ("rows:", "row:"),
    ] {
        let malformed = table.replace(from, to);
        assert!(validate(&malformed).is_err(), "{malformed}");
    }
    for invalid in [
        "table: {id: t, inputs: [facts.amount], outputs: [vars.x], rows: [['> 0', {skip: true}]], default: {signal: PASS}}",
        "table: {id: t, inputs: [facts.amount], outputs: [signal], rows: [], default: {signal: PASS}}",
        "table: {id: t, columns: [facts.amount], row: [{conditions: ['> 0'], signal: REVIEW}, {default: true, signal: PASS}]}",
    ] {
        assert!(validate(invalid).is_err(), "{invalid}");
    }
}

#[test]
fn quoted_merge_key_negative_zero_and_indexed_feature_where_validation() {
    let docs = decode("{\"a\": {\"<<\": \"val\", \"z\": -0.0}}").unwrap();
    assert_eq!(docs[0]["a"]["<<"], "val");
    assert_eq!(docs[0]["a"]["z"].to_string(), "0.0");
    assert!(decode("{\"a\": {<<: \"val\"}}").is_err());

    let neg_zero =
        "feature:\n  - id: f\n    from: users\n    lookup:\n      where: 'bucket == -0'\n";
    let docs = validate(neg_zero).unwrap();
    assert_eq!(
        docs[0]["feature"][0]["lookup"]["equals"]["bucket"],
        json!(0)
    );
    assert!(docs[0]["feature"][0]["lookup"]["equals"]["bucket"].is_i64());

    let indexed =
        "feature:\n  - id: f\n    from: users\n    lookup:\n      where: 'id == facts.ids[0]'\n";
    assert!(validate(indexed).is_err());
}

#[test]
fn contract_types_responses_only_and_untyped_service_merge_symmetry() {
    let mut types = codel_compiler::ContractTypes::default();
    types.responses.insert(
        ("api".into(), "as_int".into()),
        [("v".into(), "INTEGER".into())].into_iter().collect(),
    );
    let schema = "name: req\nfields: {flag: {type: BOOLEAN, required: true}}";

    // M2: responses-only ContractTypes must not early-return.
    let single = r#"codel: "0.1"
registry: [{when: "true", pipeline: main}]
pipeline:
  id: main
  name: Single
  step:
    - id: call
      service: api.as_int
      output: service.out
      next: chk
    - id: chk
      when: "service.out.v != null"
      rule: check
      next: end
  decision: [{default: true, results: {outcome: PASS}}]
---
rule:
  id: check
  when: "length(service.out.v) > 0"
  score: 1
"#;
    let program = compile(&["registry.yaml"], schema, |_| Ok(single.into())).unwrap();
    assert_eq!(
        types.checked_feature_types(&program).unwrap_err().code,
        "E_BINDING"
    );

    // H2: untyped + typed Service merge must be symmetric in both branch orders.
    for (first, second) in [("custom.any", "api.as_int"), ("api.as_int", "custom.any")] {
        let merged = format!(
            r#"codel: "0.1"
registry: [{{when: "true", pipeline: main}}]
pipeline:
  id: main
  name: Merged
  step:
    - id: pick
      route:
        - when: "facts.flag"
          next: a
        - default: true
          next: b
    - id: a
      service: {first}
      output: service.out
      next: chk
    - id: b
      service: {second}
      output: service.out
      next: chk
    - id: chk
      when: "service.out.extra != null"
      rule: pass_extra
      next: end
  decision: [{{default: true, results: {{outcome: PASS}}}}]
---
rule:
  id: pass_extra
  when: "true"
  score: 1
"#
        );
        let program = compile(&["registry.yaml"], schema, |_| Ok(merged.clone())).unwrap();
        assert!(
            types.checked_feature_types(&program).is_ok(),
            "order ({first}, {second}) should treat merged shape as untyped"
        );
    }
}
