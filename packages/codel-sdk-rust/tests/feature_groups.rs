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
    - when:
        all:
          - feature.declines_10m >= 1
          - feature.declines_10m < 4
      results: {outcome: REVIEW}
    - default: true
      results: {outcome: PASS}
"#;
const GROUP: &str = r#"feature_group:
  - id: card_velocity
    from: card_attempts
    source:
      available_at: published
      where:
        all:
          - subject == facts.subject
          - tenant == facts.tenant
    feature:
      - id: attempts_1h
        aggregate: {method: COUNT, window: 1h}
      - id: declines_10m
        name: Recent declines
        tags: [velocity]
        aggregate:
          method: COUNT
          window: 10min
          where: status == "declined"
      - id: age_minutes
        temporal: {method: TIME_SINCE, unit: MINUTES}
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
    assert_eq!(call.binding, "card_attempts");
    assert_eq!(call.args["dimension"], "a");
    Ok(json!({"timestamp":"occurred_at","rows":[
        {"subject":"a","tenant":"t","status":"declined","occurred_at":"1970-01-01T00:00:00Z","published":10},
        {"subject":"a","tenant":"t","status":"declined","occurred_at":"1970-01-01T00:10:00Z","published":600},
        {"subject":"a","tenant":"t","status":"declined","occurred_at":"1970-01-01T00:10:00Z","published":1201},
        {"subject":"a","tenant":"t","status":"ok","occurred_at":"1970-01-01T00:11:00Z","published":660},
        {"subject":"a","tenant":"other","status":"declined","occurred_at":"1970-01-01T00:11:00Z","published":660},
        {"subject":"b","tenant":"t","status":"declined","occurred_at":"1970-01-01T00:11:00Z","published":660}
    ]}))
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
    assert_eq!(query.window_seconds(), Some(600));
    assert!(trace.observations[0]
        .call
        .declaration
        .get("timestamp_field")
        .is_none());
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
fn bare_rows_never_infer_event_time() {
    let p = compile(GROUP).unwrap();
    for id in ["age_minutes", "attempts_1h"] {
        for data in [
            json!([]),
            json!([{"event_timestamp":60}]),
            json!({"rows":[]}),
        ] {
            let error = p
                .feature_values(
                    &[id],
                    json!({"subject":"a","tenant":"t"}),
                    1200,
                    &|_: &Call| Ok(data.clone()),
                )
                .unwrap_err();
            assert_eq!(error.code, "E_BINDING");
        }
    }
}

#[test]
fn group_members_cannot_receive_different_time_bindings() {
    let p = compile(GROUP).unwrap();
    let error = p
        .feature_values(
            &["attempts_1h", "age_minutes"],
            json!({"subject":"a","tenant":"t"}),
            1200,
            &|c: &Call| {
                let field = if c.id == "attempts_1h" {
                    "occurred"
                } else {
                    "updated"
                };
                Ok(json!({"timestamp":field,"rows":[]}))
            },
        )
        .unwrap_err();
    assert_eq!(error.code, "E_BINDING");
}

#[test]
fn inline_and_block_predicates_produce_identical_observations() {
    let structured = r#"feature:
  - id: declines_10m
    from: card_attempts
    aggregate:
      method: COUNT
      available_at: published
      where: {all: [subject == facts.subject, tenant == facts.tenant, status == "declined"]}
      window: {type: ROLLING, size: 10, unit: MINUTE}
"#;
    let flat = r#"feature:
  - id: declines_10m
    from: card_attempts
    aggregate:
      method: COUNT
      available_at: published
      window: 10min
      where:
        all:
          - subject == facts.subject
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
fn operators_support_typed_lookups_empty_history_and_group_dependencies() {
    let doc = GROUP.to_owned()
        + r#"feature:
  - id: age
    from: accounts
    temporal:
      method: TIME_SINCE
      unit: DAYS
      where: id == facts.subject
  - id: sql
    from: clients
    lookup:
      where: {all: [id == facts.subject, tenant == facts.tenant]}
      field: score
  - id: cache
    from: cache
    lookup: {where: user == facts.subject, field: score}
  - id: get
    from: get
    lookup: {where: user == facts.subject}
  - id: total
    expression: feature.declines_10m + feature.sql
"#;
    let p = compile(&doc).unwrap();
    let values = p
        .feature_values(
            &["age", "sql", "cache", "get", "total"],
            json!({"subject":"a","tenant":"t"}),
            1200,
            &|c: &Call| match c.id.as_str() {
                "age" => {
                    assert!(c.declaration.get("timestamp_field").is_none());
                    Ok(json!({"timestamp":"created_at","rows":[]}))
                }
                "sql" => {
                    assert_eq!(c.declaration["from"], "clients");
                    assert_eq!(c.args["key"], json!({"id":"a","tenant":"t"}));
                    Ok(json!({"found":true,"value":7}))
                }
                "cache" => {
                    assert_eq!(c.args, json!({"key":{"user":"a"},"field":"score"}));
                    Ok(json!({"found":true,"value":8}))
                }
                "get" => Ok(json!({"found":false})),
                "declines_10m" => rows(c),
                _ => panic!("unexpected call {}", c.id),
            },
        )
        .unwrap();
    assert_eq!(
        values,
        json!({"age":null,"sql":7,"cache":8,"get":null,"total":8})
    );
}

#[test]
fn reject_ambiguous_overrides_duplicate_members_and_invalid_operators() {
    for invalid in [
        GROUP.replace("source:", "source:\n      timestamp: occurred_at"),
        GROUP.replace("window: 10min", "window: {size: 10min, on: occurred_at}"),
        GROUP.replace("window: 10min", "window: 0min"),
        GROUP.replace("method: COUNT", "method: UNKNOWN"),
        GROUP.replace("method: COUNT", "method: COUNT, from: other"),
        GROUP.replace("where:", "by:"),
        GROUP.replace("aggregate: {", "provider: other\n        aggregate: {"),
        GROUP.replace("method: TIME_SINCE", "method: TIME_SINCE, on: another"),
        GROUP.replace("method: COUNT", "method: COUNT, unexpected: 1"),
        GROUP.replace("feature:\n", "feature: []\n"),
        GROUP.replace("    feature:", "    features:"),
        GROUP.replace("id: age_minutes", "id: age_minutes\n        fallback: -1"),
        GROUP.replace(
            "id: age_minutes",
            "id: age_minutes\n        expression: feature.x",
        ),
        format!("{GROUP}---\n{GROUP}"),
    ] {
        assert!(validate(&invalid).is_err(), "{invalid}");
    }
    for item in [
        "id: f, from: t, aggregate: {method: COUNT, where: id == 1, window: {size: 1h, on: occurred_at}}",
        "id: f, from: t, temporal: {method: TIME_SINCE, unit: DAYS, where: id == 1, on: occurred_at}",
        "id: f, from: t, timestamp: occurred_at, aggregate: {method: COUNT, where: id == 1}",
        "id: f, expression: '1', provider: bad",
        "id: f, expression: '1', aggregate: {method: COUNT}",
        "id: f, expression: '1', fallback: 0",
        "id: f, lookup: {method: GET, key: test}",
        "id: f, provider: x, lookup: {key: test, field: x}",
        "id: f, lookup: {method: SELECT, from: t, by: {}}",
        "id: f, aggregate: {method: COUNT, by: {k: x}}",
        "id: f, aggregate: {method: COUNT, from: t, by: {k: x}, window: {on: ts}}",
        "id: f, type: AGGREGATION, aggregate: {method: COUNT, from: t, by: {k: x}}",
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

#[test]
fn calendars_are_one_query_and_replay_the_recorded_interval() {
    let facts = json!({"subject":"a","tenant":"t"});
    let at = 1778846400;
    for spelling in [
        "{calendar: 3mo, include_current: false}",
        "{type: CALENDAR, size: 3, unit: MONTH, include_current: false}",
    ] {
        let p = compile(&GROUP.replace("window: 10min", &format!("window: {spelling}"))).unwrap();
        let mut record = p.record(facts.clone(), at, &|c: &Call| {
            let bounds = &c.args["window_bounds"];
            let start = bounds["start"].as_i64().unwrap();
            let end = bounds["end"].as_i64().unwrap();
            assert!(start < end && end < at);
            assert_eq!(
                c.declaration["window"],
                json!({"calendar": "3mo", "include_current": false})
            );
            let rows = [
                (start - 1, at),
                (start, at),
                (end - 1, at),
                (end, at),
                (start, at + 1),
            ]
            .map(|(event, pub_at)| {
                json!({
                    "subject": "a", "tenant": "t", "status": "declined",
                    "occurred": event, "published": pub_at
                })
            });
            Ok(json!({"timestamp": "occurred", "rows": rows}))
        });
        assert_eq!(record.result.as_ref().unwrap()["outcome"], "REVIEW");
        assert_eq!(p.replay(&record).unwrap(), record);
        record.observations[0].call.args["window_bounds"]["end"] = json!(at);
        assert_eq!(p.replay(&record).unwrap_err().code, "E_REPLAY");
    }
}
#[test]
fn reject_obsolete_or_ambiguous_window_syntax() {
    for w in [
        "1m",
        "1M",
        "last_10min",
        "01min",
        "{size: 1h}",
        "{calendar: 1h}",
        "{type: ROLLING, size: 1, unit: DAY, include_current: true}",
        "{type: CALENDAR, size: 1, unit: HOUR}",
        "{calendar: 1d, timezone: UTC}",
        "{calendar: 1d, size: 2, unit: MONTH}",
        "{size: 0, unit: MINUTE}",
        "{size: 1, unit: MINUTES}",
    ] {
        assert!(
            compile(&GROUP.replace("window: 10min", &format!("window: {w}"))).is_err(),
            "{w}"
        );
    }
}
