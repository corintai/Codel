# Offline Agent benchmark

Use this suite to check policy tooling or grade a host's proposed answers.
It exercises four domains (fraud, credit risk, data security and inference
budgets) and six tasks per domain. Run from the repository root with
Python 3.9+ and a trusted Codel CLI.

```sh
cargo build --locked -p codel-cli
python3 tests/agent/benchmark.py --cli target/debug/codel
python3 tests/agent/test_benchmark.py
```

The default run scores deterministic reference submissions. It makes no
model calls. A clean result has `source=reference`, `tasks=24`,
`semantic_pass=24` and `unexpected_changes=0`. The negative controls
check a missed boundary, a missing answer and an unrelated edit.

## Evaluate host answers

```sh
work=$(mktemp -d)
python3 tests/agent/benchmark.py --prepare "$work/tasks"
# Run the host's model on each task directory separately.
python3 tests/agent/benchmark.py --submissions "$work/tasks" > "$work/report.json"
```

Give the model only its task directory, including `prompt.txt`, and the
approved CLI and language resources. Keep the evaluator and answers
outside the model workspace. The host records the model, prompt, build,
budget and attempts. Keep the completed task folders intact. Use regular
files up to 64 KiB each. Grading runs the CLI in temporary directories
without a daemon, live providers or Action dispatch.

| Task | Check |
|---|---|
| Generate | Check the shared Feature dependency and seven frozen requests. Replacing the shared formula with zero must change at least one decision. |
| Understand | Identify the Feature source, direct dependencies and transitive consumers. |
| Edit | Change only the specified threshold. Compare the rest of the normalized pipeline and preserve comments and shared resources. |
| Repair | Restore the original behavior and pass the same shared Feature checks as Generate. |
| Verify | Supply a finite suite that passes the correct policy and exposes an outcome counterexample in the boundary mutant. |
| Migrate | Remove deprecated expression syntax, clear migration warnings and preserve normalized resources and decisions. |

[Task definitions](../../tests/agent/tasks.json) and [expected results](../../tests/agent/expected.json)
are separate. The evaluator applies only the permitted file to a clean
copy for semantic checks. It reports unauthorized file changes, lost
comments and unexpected normalized resource changes separately. Both
counts are per task. Exit 1 means at least one failure or unexpected
change. A missing submission fails its task. Passing the finite examples
does not establish equivalence outside the tested domain.
