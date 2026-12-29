use codel::Policy;
use serde_json::json;

fn compile(resources: &str, steps: &str, result: &str) -> Policy {
    let source = format!(
        r#"codel: "0.1"
registry: [{{when: "true", pipeline: count}}]
{resources}
pipeline:
  id: count
{steps}
  decision:
    - default: true
      results:
        outcome: APPROVE
        {result}
"#
    );
    let input = "name: demo\nfields: {user_id: {type: STRING, required: true}, n: {type: INTEGER, required: true}}";
    Policy::compile(&["registry.yaml"], input, |_| Ok(source.clone())).unwrap()
}

const STATE: &str = "state: [{id: calls, from: agent_counters, key: facts.user_id}]";
const INCREMENT: &str =
    "  step: [{id: add, state: calls, operation: INCREMENT, value: 1, next: end}]";

#[test]
fn impact_follows_a_fact_used_only_as_a_state_key() {
    let reader = compile(STATE, "", r#"set: {seen: "${state.calls.found}"}"#);
    assert_eq!(
        reader.inspect(Some("facts.user_id")).unwrap()["impact"],
        json!(["pipeline.count", "registry.0", "state.calls"])
    );
    let p = compile(STATE, INCREMENT, "");
    let fact = p.inspect(Some("facts.user_id")).unwrap();
    assert_eq!(fact["node"]["references"], json!(["state.calls"]));
    assert_eq!(fact["node"]["use_sites"][0]["normalized_path"], "/key");
    assert_eq!(
        fact["impact"],
        json!(["pipeline.count", "registry.0", "state.calls"])
    );
}

#[test]
fn usage_distinguishes_literal_values_from_expressions_with_the_same_text() {
    let p = compile(
        STATE,
        INCREMENT,
        r#"set: {example: "facts.user_id", actual: "${facts.user_id}"}"#,
    );
    let graph = p.usage_index();
    let pipeline = graph.describe("pipeline.count").unwrap();
    assert_eq!(
        pipeline["dependencies"]["facts.user_id"],
        json!(["/decision/0/results/set/actual"])
    );
    assert_eq!(
        graph.describe("state.calls").unwrap()["dependencies"]["facts.user_id"],
        json!(["/key"])
    );
}

#[test]
fn graph_start_and_compiled_table_input_are_fact_consumers() {
    let p = compile(
        r#"table:
  id: limits
  inputs: [facts.n]
  outputs: [signal]
  rows: [[">= 1", APPROVE]]
  default: {signal: REVIEW}"#,
        r#"  step:
    - {id: network, graph: links, start: facts.user_id, hops: 2, next: check}
    - {id: check, table: limits, next: end}"#,
        "",
    );
    let graph = p.usage_index();
    assert_eq!(
        graph.describe("facts.user_id").unwrap()["references"],
        json!(["pipeline.count"])
    );
    assert_eq!(
        graph.describe("facts.n").unwrap()["references"],
        json!(["table.limits"])
    );
}

#[cfg(feature = "runtime")]
#[test]
fn catalog_refines_a_chain_of_formulas_without_mutating_the_cached_program() {
    let p = compile(
        r#"feature:
  - {id: used, from: usage_events, aggregate: {method: SUM, field: tokens, where: subject == facts.user_id}}
  - {id: projected, expression: "feature.used + facts.n"}
  - {id: doubled, expression: "projected * 2"}
  - {id: disabled, enabled: false, from: usage_events, aggregate: {method: SUM, field: tokens, where: subject == facts.user_id}}
  - {id: inactive, expression: "disabled + 2"}"#,
        "",
        r#"set: {result: "${feature.doubled}"}"#,
    );
    let catalog = |ty: &str| {
        codel::ResourceConfig::from_value(&json!({"provider":[{
            "type":"sql","driver":"sqlite","url":"sqlite::memory:","default_schema":"main","id":"events",
            "feature_sources":{"usage_events":{
                "field":"records","fields":{"subject":"STRING","tokens":ty,"at":"INTEGER"},"timestamp":"at",
                "aggregate":{"dimensions":["subject"],"methods":["SUM"]}
            }}
        }]})).unwrap().catalog()
    };
    let integers = p.with_catalog(&catalog("INTEGER")).unwrap();
    for name in ["feature.disabled", "feature.inactive"] {
        let node = &integers.inspect(Some(name)).unwrap()["node"];
        assert_eq!(node["type"], "?");
        assert!(node["input_type"].is_null() && node["timestamp"].is_null());
    }
    let numbers = integers.with_catalog(&catalog("NUMBER")).unwrap();
    for name in ["feature.used", "feature.projected", "feature.doubled"] {
        for (policy, ty) in [(&p, "?"), (&integers, "INTEGER"), (&numbers, "NUMBER")] {
            assert_eq!(
                policy.inspect(Some(name)).unwrap()["node"]["type"],
                ty,
                "{name}"
            );
        }
    }
    assert_eq!(
        numbers.with_catalog(&catalog("STRING")).unwrap_err().code,
        "E_BINDING"
    );
}

#[cfg(feature = "runtime")]
#[test]
fn inherited_state_type_is_not_an_explicit_type_on_rebind() {
    let p = compile(STATE, INCREMENT, "");
    let catalog = |types: &[&str]| {
        codel::ResourceConfig::from_value(&json!({"provider":[{
            "id":"counts","type":"sql","driver":"sqlite","path":"counts.sqlite",
            "state_stores":{"agent_counters":{"description":"Counts","key_types":["STRING"],"value_types":types}}
        }]})).unwrap().catalog()
    };
    let bound = p.with_catalog(&catalog(&["INTEGER"])).unwrap();
    let ambiguous = catalog(&["INTEGER", "STRING"]);
    assert_eq!(
        bound.check_catalog(&ambiguous).unwrap_err().code,
        "E_BINDING"
    );
    assert_eq!(
        bound.with_catalog(&ambiguous).unwrap_err().code,
        "E_BINDING"
    );
}
