use super::*;
use backtest::{
    prepare_supplement, run_supplemented, FrozenReply, Source, Supplement, SupplementOptions,
    SupplementedRow,
};

const EMPTY: &str = r#"codel: "0.1"
registry: [{pipeline: evaluate, when: "true"}]
pipeline:
  id: evaluate
  decision:
    - default: true
      results: {outcome: APPROVE}
"#;

fn empty(base: &Policy) -> Record {
    base.record(json!({"user":"secret"}), 1000, &codel::Unbound)
}
fn historical(response: codel::Result<Value>) -> FrozenReply {
    FrozenReply {
        source: Source::Historical,
        source_id: "frozen".into(),
        available_at: Some(999),
        response,
    }
}
fn reply(n: i64) -> Value {
    json!({"status":200,"body":{"score":n}})
}
fn supplied(plan: Plan<'_>, r: &Record) -> Vec<Supplement> {
    prepare_supplement(plan, r, false, |_| Ok(Some(historical(Ok(reply(7)))))).unwrap()
}
fn compare(plan: Plan<'_>, r: &Record, entries: Vec<Supplement>) -> Value {
    let mut pair = Value::Null;
    let reports = run_supplemented(
        plan,
        SupplementOptions {
            allow_mock: true,
            workers: 1,
        },
        [Ok(SupplementedRow {
            row: Row {
                id: "one".into(),
                record: r.clone(),
            },
            observations: entries,
        })],
        |row| {
            pair = json!(row);
            Ok(())
        },
        |_| {},
        || false,
    )
    .unwrap();
    assert_eq!(reports.summary["total"], 1);
    pair
}

fn parallel(keys: &[&str]) -> Policy {
    let members = keys
        .iter()
        .enumerate()
        .map(|(i, key)| format!("{{id: s{i}, service: scoring.lookup, params: {{item: {key}}}}}"))
        .collect::<Vec<_>>()
        .join(", ");
    let doc = LOOKUP
        .replace(FIRST, "")
        .replace(
            "{id: second, service: scoring.lookup, next: end}",
            &format!("{{id: collect, parallel: [{members}], next: end}}"),
        )
        .replace("service.second", "service.s0");
    policy(&doc)
}

#[test]
fn p2a_3_atomic_parallel_group_and_original_order() {
    let base = parallel(&["A", "B"]);
    let candidate = parallel(&["A", "X", "B"]);
    let r = record(&base, true, Some(7));
    let plan = Plan {
        baseline: &base,
        candidate: &candidate,
    };
    let mut extra = supplied(plan, &r);
    assert_eq!(extra.len(), 1);
    assert_eq!(extra[0].observation.call.args["params"]["item"], "X");
    let result = compare(plan, &r, extra.clone());
    let c = &result["candidate"];
    assert_eq!(c["observations_used"], json!([0, 1]));
    assert_eq!(c["supplement_used"], json!([0]));
    assert_eq!(c["evidence_used"][1]["source"], "historical");
    assert_eq!(c["evidence_used"][2]["index"], 1);
    assert_eq!(c["source_substituted"], true);
    assert_eq!(result["diff"]["changed"], false);
    assert_eq!(result["diff"]["observations_changed"], true);
    let mut conflict = extra[0].clone();
    conflict.observation.response = Ok(reply(0));
    extra.push(conflict);
    for entries in [vec![], extra.clone()] {
        let row = compare(plan, &r, entries);
        assert_eq!(row["status"], "missing");
        assert_eq!(row["candidate"]["evidence_used"], json!([]));
    }
    extra[0].observation = r.observations[0].clone();
    for keys in [["B", "A"], ["A", "A"]] {
        let candidate = parallel(&keys);
        let row = compare(
            Plan {
                candidate: &candidate,
                ..plan
            },
            &r,
            extra.clone(),
        );
        assert_eq!(row["status"], "missing");
        assert_eq!(row["candidate"]["evidence_used"], json!([]));
    }
}

#[test]
fn p2a_3_5_ambiguity_indices_and_recorded_timeout_win_over_extra_data() {
    let one = parallel(&["A", "B"]);
    let none = policy(EMPTY);
    let blank = empty(&none);
    let plan = Plan {
        baseline: &none,
        candidate: &one,
    };
    let mut supplied = supplied(plan, &blank);
    let good = supplied.remove(0);
    let other = supplied.remove(0);
    let mut different = good.clone();
    different.observation.response = Ok(reply(1));
    let mut mock = different.clone();
    mock.source = Source::Mock;
    mock.available_at = None;
    let row = compare(
        plan,
        &blank,
        vec![mock.clone(), good.clone(), other.clone()],
    );
    assert_eq!(row["candidate"]["supplement_used"], json!([1, 2]));
    assert_eq!(row["candidate"]["decision"]["outcome"], "APPROVE");
    let row = compare(plan, &blank, vec![mock, good.clone(), different, other]);
    assert_eq!(
        row["candidate"]["candidate_indices"],
        json!([1, 2]),
        "{row}"
    );
    assert_eq!(row["candidate"]["index_source"], "supplement");
    let renamed = parallel(&["A", "B"]);
    let original = one.record(json!({"user":"secret"}), 1000, &|c: &Call| {
        if c.args["params"]["item"] == "A" {
            Err(err("E_TIMEOUT", "slow"))
        } else {
            Ok(reply(7))
        }
    });
    let row = compare(
        Plan {
            baseline: &one,
            candidate: &renamed,
        },
        &original,
        vec![good],
    );
    assert_eq!(row["candidate"]["decision"]["outcome"], "DECLINE");
    assert_eq!(row["candidate"]["supplement_used"], json!([]));
    assert_eq!(row["candidate"]["observations_used"], json!([0, 1]));
}

const DERIVED: &str = r#"feature:
  - id: quantity
    from: quantity
    lookup: {where: id == 'k'}
  - id: doubled
    expression: feature.quantity + feature.quantity
"#;
#[test]
fn p2a_2_4_cache_lookup_miss_null_and_visibility() {
    let base = policy(&(EMPTY.to_owned() + DERIVED));
    let candidate = policy(
        &(EMPTY.replace(
            "    - default:",
            "    - when: feature.quantity == null\n      results: {outcome: HOLD}\n    - when: feature.doubled > 5\n      results: {outcome: DECLINE}\n    - default:",
        ) + DERIVED),
    );
    let r = empty(&base);
    let plan = Plan {
        baseline: &base,
        candidate: &candidate,
    };
    let mut calls = 0;
    let mut extra = prepare_supplement(plan, &r, false, |c| {
        calls += 1;
        assert_eq!(c.kind, "lookup");
        Ok(Some(historical(Ok(json!({"found":true,"value":4})))))
    })
    .unwrap();
    assert_eq!(calls, 1);
    let row = compare(plan, &r, extra.clone());
    assert_eq!(row["candidate"]["decision"]["outcome"], "DECLINE");
    assert_eq!(
        row["candidate"]["evidence_used"][0]["classification"],
        "newly_reached"
    );
    let gap = compare(plan, &r, vec![]);
    assert_eq!(gap["candidate"]["reason"], "unrecorded_call");
    assert!(gap.get("diff").is_none());
    let changed = policy(
        &(EMPTY.replace(
            "    - default:",
            "    - when: feature.quantity == null\n      results: {outcome: HOLD}\n    - when: feature.doubled > 6\n      results: {outcome: DECLINE}\n    - default:",
        ) + DERIVED),
    );
    for value in [json!({"found":false}), json!({"found":true,"value":null})] {
        let original = candidate.record(r.facts.clone(), r.as_of, &|_: &Call| Ok(value.clone()));
        let row = compare(
            Plan {
                baseline: &candidate,
                candidate: &changed,
            },
            &original,
            extra.clone(),
        );
        assert_eq!(row["candidate"]["observations_used"], json!([0]));
        assert_eq!(row["candidate"]["supplement_used"], json!([]));
    }
    extra[0].observation.response = Err(err("E_AS_OF_UNAVAILABLE", "sensitive"));
    let row = compare(plan, &r, extra);
    assert_eq!(row["status"], "missing");
    assert_eq!(row["candidate"]["code"], "E_AS_OF_UNAVAILABLE");
    assert!(!row.to_string().contains("sensitive"));
}

#[test]
fn p2a_6_changed_arguments_require_new_evidence() {
    let base = parallel(&["A", "B"]);
    let r = record(&base, false, Some(7));
    for candidate in [parallel(&["A", "C"]), parallel(&["X", "Y"])] {
        let plan = Plan {
            baseline: &base,
            candidate: &candidate,
        };
        assert_eq!(compare(plan, &r, vec![])["status"], "missing");
        let row = compare(plan, &r, supplied(plan, &r));
        assert_eq!(row["candidate"]["source_substituted"], true);
        assert_eq!(row["diff"]["changed"], false);
        assert_eq!(row["diff"]["observations_changed"], true);
    }
}

#[test]
fn p2a_8_state_writable_services_and_original_limits() {
    let base = policy(STATE);
    let changed = policy(&STATE.replace("value: 1", "value: 2"));
    let r = base.record(json!({"user":"u"}), 1000, &|c: &Call| {
        Ok(if c.kind == "state" {
            json!({"found":false})
        } else {
            json!({"committed":true})
        })
    });
    let plan = Plan {
        baseline: &base,
        candidate: &changed,
    };
    let entries = prepare_supplement(plan, &r, false, |_| panic!("no writes")).unwrap();
    let row = compare(plan, &r, entries);
    assert_eq!(row["candidate"]["kind"], "commit");
    assert_eq!(row["status"], "missing");
    let writable = policy(&LOOKUP.replace(FIRST, ""));
    let mut observation = record(&writable, false, Some(7)).observations.remove(0);
    for forged in [false, true] {
        if forged {
            observation.call.declaration["operations"]["lookup"]["parallel"] = json!(true);
        }
        let entry = Supplement {
            source: Source::Historical,
            source_id: "x".into(),
            available_at: Some(10),
            observation: observation.clone(),
        };
        assert_eq!(
            entry.validate(&writable, 1000, false).unwrap_err().code,
            "E_DATASET"
        );
    }
    let none = policy(EMPTY);
    let candidate = policy(LOOKUP);
    let mut r = empty(&none);
    r.limits.max_provider_calls = 0;
    let plan = Plan {
        baseline: &none,
        candidate: &candidate,
    };
    let row = compare(plan, &r, vec![]);
    assert_eq!(row["candidate"]["code"], "E_EXECUTION_LIMIT");
}

#[test]
fn p2a_9_bounded_ordered_window_and_cancellation() {
    let base = policy(EMPTY);
    let candidate = parallel(&["A", "B"]);
    let r = empty(&base);
    let plan = Plan {
        baseline: &base,
        candidate: &candidate,
    };
    let config = SupplementOptions {
        allow_mock: false,
        workers: 3,
    };
    let admitted = Cell::new(0);
    let written = Cell::new(0);
    let items = (0..13).map(|i| {
        assert!(admitted.get() - written.get() < 3);
        admitted.set(i + 1);
        Ok(SupplementedRow {
            row: Row {
                id: i.to_string(),
                record: r.clone(),
            },
            observations: supplied(plan, &r),
        })
    });
    let output = run_supplemented(
        plan,
        config,
        items,
        |row| {
            assert_eq!(row.index, written.get());
            if row.index == 0 {
                assert_eq!(admitted.get(), 3);
            }
            written.set(written.get() + 1);
            Ok(())
        },
        |n| assert_eq!(n, written.get()),
        || false,
    )
    .unwrap();
    assert_eq!(output.summary["comparable"], 13);
    let stop = std::sync::atomic::AtomicBool::new(false);
    let items = (0..10).map(|i| {
        Ok(SupplementedRow {
            row: Row {
                id: i.to_string(),
                record: r.clone(),
            },
            observations: vec![],
        })
    });
    let result = run_supplemented(
        plan,
        config,
        items,
        |_| Ok(()),
        |_| stop.store(true, Ordering::Relaxed),
        || stop.load(Ordering::Relaxed),
    );
    assert_eq!(result.err().unwrap().code, "E_CANCELLED");
}

#[test]
fn p2a_3_partial_preparation_keeps_evidence_but_never_commits_a_partial_group() {
    let base = policy(EMPTY);
    let candidate = parallel(&["X", "Y", "Z"]);
    let r = empty(&base);
    let plan = Plan {
        baseline: &base,
        candidate: &candidate,
    };
    let extra = prepare_supplement(plan, &r, false, |call| {
        match call.args["params"]["item"].as_str() {
            Some("X") => Ok(Some(historical(Ok(reply(7))))),
            Some("Y") => Ok(None),
            _ => panic!("preparation advanced past the gap"),
        }
    })
    .unwrap();
    assert_eq!(extra.len(), 1);
    let pair = compare(plan, &r, extra);
    assert_eq!(pair["candidate"]["reason"], "unrecorded_call");
    assert_eq!(pair["candidate"]["evidence_used"], json!([]));
}

#[test]
fn newly_reached_graph_preserves_hops_in_source_comparison() {
    let doc = EMPTY.replace("  decision:", "  step:\n    - {id: g, graph: links, start: facts.user, hops: 2, when: \"false\", next: end}\n  decision:");
    let base = policy(&doc);
    let r = empty(&base);
    for (hops, label) in [(2, "newly_reached"), (3, "substitution")] {
        let candidate = policy(
            &doc.replace("false", "true")
                .replace("hops: 2", &format!("hops: {hops}")),
        );
        let plan = Plan {
            baseline: &base,
            candidate: &candidate,
        };
        let extra = prepare_supplement(plan, &r, false, |_| {
            Ok(Some(historical(Ok(json!({"complete":true,"count":2})))))
        })
        .unwrap();
        let row = compare(plan, &r, extra);
        assert_eq!(
            row["candidate"]["evidence_used"][0]["classification"],
            label
        );
    }
}
