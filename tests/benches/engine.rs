//! In-process benchmark. Compilation, warm evaluation and parallel throughput are separate.
use codel::{Policy, Unbound};
use serde_json::json;
use std::{hint::black_box, time::Instant};

fn synthetic(count: usize) -> Policy {
    let mut source = String::from("codel: \"0.2\"\nregistry: [{pipeline: bench, when: 'true'}]\n");
    let mut names = Vec::new();
    for i in 0..count {
        names.push(format!("r{i}"));
        source.push_str(&format!(
            "---\nrule: {{id: r{i}, name: Threshold, when: facts.amount >= {i}, score: 1}}\n"
        ));
    }
    source.push_str(&format!("---\nruleset: {{id: checks, mode: all, rules: [{}], conclusion: [{{default: true, signal: pass}}]}}\n",names.join(", ")));
    source.push_str("---\npipeline: {id: bench, name: Benchmark, entry: evaluate, steps: [{step: {id: evaluate, name: Evaluate, type: ruleset, ruleset: checks, next: end}}], decision: [{default: true, results: {outcome: approve}}]}\n");
    Policy::compile(
        &["registry.yaml"],
        "name: sample\nfields: {amount: {type: integer, required: true}}",
        |_| Ok(source.clone()),
    )
    .unwrap()
}
fn main() {
    println!("rules,roots,compile_us,trace,iterations,p50_ns,p95_ns,p99_ns,workers,qps");
    for n in [1, 100, 1000, 10000] {
        let t = Instant::now();
        let roots = if n == 10000 { 4 } else { 1 };
        let policies: Vec<_> = (0..roots).map(|_| synthetic(n / roots)).collect();
        let compile = t.elapsed().as_micros();
        let facts = json!({"amount":n/2});
        let count = (100000 / n).clamp(100, 10000);
        for trace in [false, true] {
            let run = || {
                for policy in &policies {
                    let result = if trace {
                        policy.record(facts.clone(), 0, &Unbound).result
                    } else {
                        policy.execute(facts.clone(), 0, &Unbound)
                    };
                    assert_eq!(black_box(result.unwrap())["outcome"], "approve");
                }
            };
            for _ in 0..5 {
                run();
            }
            let mut samples: Vec<_> = (0..count)
                .map(|_| {
                    let start = Instant::now();
                    run();
                    start.elapsed().as_nanos()
                })
                .collect();
            samples.sort_unstable();
            let workers = 4;
            let started = Instant::now();
            std::thread::scope(|s| {
                for _ in 0..workers {
                    s.spawn(|| {
                        for _ in 0..count {
                            run()
                        }
                    });
                }
            });
            let qps = (workers * count) as f64 / started.elapsed().as_secs_f64();
            println!(
                "{n},{roots},{compile},{trace},{count},{},{},{},{workers},{qps:.0}",
                samples[count / 2],
                samples[count * 95 / 100],
                samples[count * 99 / 100]
            );
        }
    }
}
