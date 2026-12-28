use super::*;
use rusqlite::{Connection, OpenFlags};

pub(super) fn equivalent(json_dir: &Path, sql_dir: &Path) {
    let expected = read(&json_dir.join("manifest.json"));
    let m = read(&sql_dir.join("manifest.json"));
    assert_eq!(expected["output_format"], "jsonl");
    assert_eq!(m["output_format"], "sqlite");
    assert_eq!(m["sqlite_schema_version"], 1);
    assert!(m["executed_at"].as_u64().unwrap() > 1_000_000_000_000);
    assert!(m["duration_ms"].as_u64().is_some());
    assert_ne!(m["run_id"], expected["run_id"]);
    for key in [
        "row_count",
        "dataset_sha256",
        "mode",
        "evidence_tier",
        "candidate",
        "baseline",
        "decisions_sha256",
        "initial_state",
    ] {
        assert_eq!(m[key], expected[key], "{key}");
    }
    let path = sql_dir.join("results.sqlite");
    assert_eq!(m["files"], json!({"results.sqlite":digest(&path)}));
    assert_eq!(
        fs::read_dir(sql_dir).unwrap().count(),
        if m.get("saved_baseline").is_some() {
            3
        } else {
            2
        }
    );
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let check: String = db
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(check, "ok");
    let row_json = |r: &rusqlite::Row, i| -> Value {
        r.get::<_, Option<String>>(i)
            .unwrap()
            .map(|v| serde_json::from_str(&v).unwrap())
            .unwrap_or(Value::Null)
    };
    let mut stmt=db.prepare("SELECT sample_index,id,as_of,status,baseline_json,candidate_json,diff_json,changed,outcome_changed,baseline_outcome,candidate_outcome FROM decisions ORDER BY sample_index").unwrap();
    let mut rows = stmt.query([]).unwrap();
    for item in lines(&fs::read(json_dir.join("decisions.jsonl")).unwrap()) {
        let r = rows.next().unwrap().unwrap();
        assert_eq!(item["index"], r.get::<_, usize>(0).unwrap());
        assert_eq!(item["id"], r.get::<_, String>(1).unwrap());
        assert_eq!(item["as_of"], r.get::<_, i64>(2).unwrap());
        assert_eq!(item["status"], r.get::<_, String>(3).unwrap());
        for (key, i) in [("baseline", 4), ("candidate", 5), ("diff", 6)] {
            assert_eq!(item[key], row_json(r, i));
        }
        for (key, i) in [("changed", 7), ("outcome_changed", 8)] {
            assert_eq!(
                item["diff"][key].as_bool(),
                r.get::<_, Option<bool>>(i).unwrap()
            );
        }
        for (key, i) in [("baseline", 9), ("candidate", 10)] {
            assert_eq!(
                item[key]["decision"]["outcome"].as_str(),
                r.get::<_, Option<String>>(i).unwrap().as_deref()
            );
        }
    }
    assert!(rows.next().unwrap().is_none());
    let errors = db
        .prepare("SELECT error_json FROM errors ORDER BY sample_index,side")
        .unwrap()
        .query_map([], |r| Ok(row_json(r, 0)))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(
        errors,
        lines(&fs::read(json_dir.join("errors.jsonl")).unwrap())
    );
    db.query_row(
        "SELECT summary_json,transitions_json,coverage_json FROM run_reports",
        [],
        |r| {
            for (i, name) in ["summary", "transitions", "coverage"].iter().enumerate() {
                assert_eq!(row_json(r, i), read(&json_dir.join(format!("{name}.json"))));
            }
            Ok(())
        },
    )
    .unwrap();
}

#[test]
fn strict_record_both_sides_and_sqlite_indexes() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    dataset(root, &fixture(), 3);
    check(
        cmd(root, example(), "json").args(JSONL).output().unwrap(),
        0,
    );
    check(cmd(root, example(), "db").output().unwrap(), 0);
    equivalent(&root.join("json"), &root.join("db"));
    let db = Connection::open(root.join("db/results.sqlite")).unwrap();
    for (query, index) in [
        ("SELECT * FROM decisions WHERE id='tx-1'", "INDEX"),
        (
            "SELECT * FROM decisions WHERE changed=1 AND sample_index>0 ORDER BY sample_index LIMIT 10",
            "changed_samples",
        ),
        (
            "SELECT * FROM decisions WHERE outcome_changed=1 AND sample_index>0 ORDER BY sample_index LIMIT 10",
            "outcome_changed_samples",
        ),
        (
            "SELECT * FROM side_results WHERE code IS NOT NULL AND side='candidate'",
            "side_errors",
        ),
    ] {
        let plan = db.prepare(&format!("EXPLAIN QUERY PLAN {query}")).unwrap()
            .query_map([], |r| r.get::<_,String>(3)).unwrap()
            .collect::<rusqlite::Result<Vec<_>>>().unwrap().join("\n");
        assert!(plan.contains(index), "{plan}");
        assert!(!plan.contains("MATERIALIZE") && !plan.contains("SCAN "), "{plan}");
    }
    let shared: bool = db
        .query_row(
            "SELECT count(DISTINCT decision_id)=1 AND count(*)=6 FROM side_results",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(shared);
}
