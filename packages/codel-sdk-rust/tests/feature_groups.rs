use codel::{validate, Call, Policy, Result, Value};
use serde_json::json;

const INPUT: &str = r#"name: attempt
fields:
  subject: {type: STRING, required: true}
  tenant: {type: STRING, required: true}
"#;
const ROOT: &str = r#"codel: "0.1"
import: {features: [history.yaml]}
registry: [{when: "true", pipeline: p}]
pipeline:
  id: p
  name: Review
  decision:
    - when: feature.declines_10m >= 1 && feature.declines_10m < 4
      results: {outcome: REVIEW}
    - default: true
      results: {outcome: PASS}
"#;
const GROUP: &str = r#"feature_group:
  - id: card_velocity
    provider: card_pg
    source:
      from: card_attempts
      by: {subject: "${facts.subject}"}
      timestamp: occurred_at
      available_at: published
      where: tenant == facts.tenant
    feature:
      - id: attempts_1h
        aggregate: {method: COUNT, window: 1h}
      - id: declines_10m
        name: Recent declines
        tags: [velocity]
        aggregate:
          method: COUNT
          window: 10m
          where: status == "declined"
      - id: age_minutes
        temporal: {method: TIME_SINCE, unit: MINUTES}
        fallback: -1
"#;
fn compile(history: &str) -> Result<Policy> {
    Policy::compile(&["registry.yaml"], INPUT, |file| {
        Ok(if file == "registry.yaml" {
            ROOT
        } else {
            history
        }
        .to_owned())
    })
}

fn rows(call: &Call) -> Result<Value> {
    assert_eq!(call.binding, "card_pg");
    assert_eq!(call.args["dimension"], "a");
    Ok(json!([
        {"subject":"a","tenant":"t","status":"declined","occurred_at":"1970-01-01T00:00:00Z","published":10},
        {"subject":"a","tenant":"t","status":"declined","occurred_at":"1970-01-01T00:10:00Z","published":600},
        {"subject":"a","tenant":"t","status":"declined","occurred_at":"1970-01-01T00:10:00Z","published":1201},
        {"subject":"a","tenant":"t","status":"ok","occurred_at":"1970-01-01T00:11:00Z","published":660},
        {"subject":"a","tenant":"other","status":"declined","occurred_at":"1970-01-01T00:11:00Z","published":660},
        {"subject":"b","tenant":"t","status":"declined","occurred_at":"1970-01-01T00:11:00Z","published":660}
    ]))
}

#[test]
fn group_only_import_has_independent_lazy_members_and_flat_provider_calls() {
    let p = compile(GROUP).unwrap();
    let facts = json!({"subject":"a","tenant":"t"});
    let trace = p.record(facts.clone(), 1200, &rows);
    assert_eq!(trace.result.as_ref().unwrap()["outcome"], "REVIEW");
    assert_eq!(trace.observations.len(), 1);
    assert_eq!(trace.observations[0].call.id, "declines_10m");
    assert_eq!(p.replay(&trace).unwrap(), trace);
    let catalog = p.feature_catalog(Some("velocity"));
    assert_eq!(catalog["declines_10m"]["definition"]["id"], "declines_10m");
    assert_eq!(
        catalog["declines_10m"]["definition"]["name"],
        "Recent declines"
    );
    assert_eq!(catalog.as_object().unwrap().len(), 1);
    let query = p.feature_query("declines_10m").unwrap();
    assert_eq!(query.window_seconds, Some(600));
    assert_eq!(query.timestamp, "occurred_at");
    assert_eq!(query.predicates.len(), 2);
    assert_eq!(
        p.feature_values(
            &["age_minutes", "attempts_1h", "declines_10m"],
            facts,
            1200,
            &rows
        )
        .unwrap(),
        json!({"age_minutes":20,"attempts_1h":3,"declines_10m":1})
    );
}

#[test]
fn structured_and_flat_declarations_produce_identical_observations() {
    let structured = r#"feature:
  - id: declines_10m
    provider: card_pg
    aggregate:
      method: COUNT
      from: card_attempts
      by:
        tenant: ${facts.tenant}
        subject: ${facts.subject}
      available_at: published
      where: status == "declined"
      window: {size: 10m, on: occurred_at}
"#;
    let flat = r#"feature:
  - id: declines_10m
    type: AGGREGATION
    provider: card_pg
    entity: card_attempts
    method: COUNT
    dimension: subject
    dimension_value: ${facts.subject}
    timestamp_field: occurred_at
    available_at_field: published
    window: 10m
    when:
      all:
        - tenant == facts.tenant
        - status == "declined"
"#;
    let run = |s| {
        compile(s)
            .unwrap()
            .record(json!({"subject":"a","tenant":"t"}), 1200, &rows)
    };
    let a = run(structured);
    let b = run(flat);
    assert_eq!(a.result.as_ref().unwrap()["outcome"], "REVIEW");
    assert_ne!(a.revision, b.revision);
    assert_eq!(a.observations, b.observations);
    assert_eq!(a.result, b.result);
}

#[test]
fn operators_support_typed_lookups_temporal_fallback_and_group_dependencies() {
    let doc = GROUP.to_owned()
        + r#"feature:
  - id: age
    provider: history
    fallback: 9.0
    temporal:
      method: TIME_SINCE
      unit: DAYS
      from: accounts
      by: {id: "${facts.subject}"}
      on: created_at
  - id: sql
    provider: profiles
    lookup:
      method: SELECT
      from: risk.clients
      by: {id: "${facts.subject}", tenant: "${facts.tenant}"}
      field: score
  - id: cache
    provider: redis
    lookup: {method: HGET, key: "user:${facts.subject}", field: score}
  - id: get
    provider: redis
    lookup: {method: GET, key: "${facts.subject}"}
    fallback: 4
  - id: total
    expression: feature.declines_10m + feature.get
"#;
    let p = compile(&doc).unwrap();
    let values = p
        .feature_values(
            &["age", "sql", "cache", "total"],
            json!({"subject":"a","tenant":"t"}),
            1200,
            &|c: &Call| match c.id.as_str() {
                "age" => {
                    assert_eq!(c.declaration["timestamp_field"], "created_at");
                    Ok(json!([]))
                }
                "sql" => {
                    assert_eq!(c.declaration["lookup"]["table"], "risk.clients");
                    assert_eq!(c.args["key"], json!({"id":"a","tenant":"t"}));
                    Ok(json!({"found":true,"value":7}))
                }
                "cache" => {
                    assert_eq!(c.args, json!({"key":"user:a","field":"score"}));
                    Ok(json!({"found":true,"value":8}))
                }
                "get" => Ok(json!({"found":false})),
                "declines_10m" => rows(c),
                _ => panic!("unexpected call {}", c.id),
            },
        )
        .unwrap();
    assert_eq!(values, json!({"age":9,"sql":7,"cache":8,"total":5}));
}

#[test]
fn reject_ambiguous_overrides_duplicate_members_and_invalid_operators() {
    for invalid in [
        GROUP.replace("window: 10m", "window: 0m"),
        GROUP.replace("method: COUNT", "method: SUM"),
        GROUP.replace("method: COUNT", "method: COUNT, from: other"),
        GROUP.replace("by: {subject: \"${facts.subject}\"}", "by: {}"),
        GROUP.replace("aggregate: {", "provider: other\n        aggregate: {"),
        GROUP.replace("method: TIME_SINCE", "method: TIME_SINCE, on: another"),
        GROUP.replace("method: COUNT", "method: COUNT, unexpected: 1"),
        GROUP.replace("feature:\n", "feature: []\n"),
        GROUP.replace("    feature:", "    features:"),
        GROUP.replace("fallback: -1", "fallback: bad"),
        GROUP.replace(
            "id: age_minutes",
            "id: age_minutes\n        expression: feature.x",
        ),
        format!("{GROUP}---\n{GROUP}"),
    ] {
        assert!(validate(&invalid).is_err(), "{invalid}");
    }
    for item in [
        "id: f, expression: '1', provider: bad",
        "id: f, expression: '1', aggregate: {method: COUNT}",
        "id: f, expression: '1', fallback: 0",
        "id: f, lookup: {method: GET, key: test}",
        "id: f, provider: x, lookup: {method: GET, key: test, field: x}",
        "id: f, provider: x, lookup: {method: SELECT, from: t, by: {}}",
        "id: f, provider: x, aggregate: {method: COUNT, by: {k: x}}",
        "id: f, provider: x, aggregate: {method: COUNT, from: t, by: {k: x}, window: {on: ts}}",
        "id: f, provider: x, type: AGGREGATION, aggregate: {method: COUNT, from: t, by: {k: x}}",
    ] {
        assert!(
            validate(&format!("feature: [{{{item}}}]")).is_err(),
            "{item}"
        );
    }
    let duplicate = format!("{GROUP}feature: [{{id: declines_10m, expression: '1'}}]");
    assert_eq!(compile(&duplicate).unwrap_err().code, "E_DUPLICATE_ID");
    assert!(compile(&GROUP.replace("facts.subject", "facts.unknown")).is_err());
    let cycle = GROUP.replace("tags: [velocity]", "dependencies: [declines_10m]");
    let error = compile(&cycle).unwrap_err();
    assert_eq!(error.code, "E_INVALID_GRAPH");
    assert_eq!(error.source, "history.yaml");
    assert_eq!(error.field, "/feature_group/0/feature/1");
}
