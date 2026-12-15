//! Use the same local policy as the binding benchmarks. No live I/O.
use codel::{Call, Policy, Progress, Value};
use serde_json::json;
use std::{hint::black_box, path::Path, time::Instant};
fn measure(label: &str, mut task: impl FnMut()) {
    for _ in 0..100 {
        task();
    }
    let mut ns: Vec<_> = (0..1000)
        .map(|_| {
            let start = Instant::now();
            task();
            start.elapsed().as_nanos()
        })
        .collect();
    ns.sort_unstable();
    println!("{label},{},{},{}", ns[499], ns[949], ns[989]);
}
fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("policies/case-review");
    let p = Policy::load(&root, "registry.yaml", "input-schema.yaml").unwrap();
    let facts: Value = serde_json::from_str(include_str!("../bindings/request.json")).unwrap();
    let mock = |call: &Call| {
        Ok(if call.kind == "commit" {
            json!({"committed":true})
        } else {
            json!({"found":false})
        })
    };
    let rec = p.record(facts.clone(), 0, &mock);
    assert_eq!(rec.result.as_ref().unwrap()["outcome"], "APPROVE");
    println!("method,p50_ns,p95_ns,p99_ns");
    measure("rust_sync", || {
        black_box(p.execute(facts.clone(), 0, &mock).unwrap());
    });
    measure("rust_resume", || {
        let mut step = p.start(facts.clone(), 0, Default::default(), false);
        loop {
            match step {
                Progress::Complete(r) => {
                    black_box(r.result.unwrap());
                    break;
                }
                Progress::Pending(call, next) => step = next.resume(mock(&call)),
            }
        }
    });
    measure("replay", || {
        black_box(p.replay(&rec).unwrap());
    });
    measure("historical_diff", || {
        black_box(p.compare_record(&p, &rec).unwrap().result.unwrap());
    });
}
