# Codel scenario tests

Run from the repository root. The test package uses the public Rust SDK, a
bundled SQLite library and synthetic data. No database server, API token or
network connection is needed once Cargo has fetched the dependencies.

```sh
cargo test --locked -p codel-tests
cargo test --locked -p codel-tests matrix::risk
cargo test --locked -p codel-tests payments::
cargo test --locked -p codel-tests cases::
cargo test --locked -p codel-tests ingestion::
cargo test --locked -p codel-tests contracts::
cargo test --locked --workspace --all-features
```

## Documentation checks

Run from the repository root after editing a guide, the spec or the toolkit.

```sh
cargo build --locked -p codel-cli
python3 scripts/check_docs.py
```

The check uses Git's file list. Stage new Markdown files first. It resolves
local links, checks the exported spec and toolkit in isolation, compares
command options with CLI help, and builds Catalogs from complete Bindings
examples. It also compares the risk snapshot with a fresh export.
No live provider credentials are required.

## Focused regression tests

The workspace command above includes each suite below. Run an individual
suite when changing the corresponding behavior.

| Behavior | Command |
|---|---|
| Expression precedence, mapping paths, interpolation and limits | `cargo test --locked -p codel-lang --test expressions` |
| YAML decoding, input schemas, import limits and diagnostics | `cargo test --locked -p codel-compiler --test contracts` |
| Numeric semantics, input validation and concurrent providers | `cargo test --locked -p codel-engine --lib` |
| Service failure statuses, table thresholds, request isolation and replay | `cargo test --locked -p codel --all-features --test parallel_table` |
| State transactions, failed reads and lost commit acknowledgements | `cargo test --locked -p codel-tests --test scenarios cases::` |
| CLI home selection, catalog refresh and offline checks | `cargo test --locked -p codel-cli --test catalog` |
| In-memory grants, catalog privacy and atomic reload | `cargo test --locked -p codel --features runtime --test runtime_catalog` |
| C ABI request handling, callbacks and continuation tokens | `cargo test --locked -p codel-ffi --lib` |

Run `bash tests/bindings/run.sh` to check Python, Node, Java and Go against
[shared expectations](../../tests/bindings/expected.json). Each binding replays all
four numeric records and checks the full decision, including the maximum
exact integer. The suite also checks overlapping calls, the failing batch
index and a lost commit acknowledgement without a second write.

### Feature reads and daemon limits

```sh
cargo test --locked -p codel-runtime --lib sqlite_
cargo test --locked -p codel-engine --lib percentile_tests
cargo test --locked -p codel-cli --bin codel --test daemon
```

The SQLite cases compare logical observations and replay with
`QueryTrace::physical_queries()` and `reused_scans()`. SUM and AVG over
one identical projection and window produce two observations from one
query. A skipped branch reads nothing. A different SQL window or 4,097
samples requires a second query. Members reading the same JSON snapshot
apply their own filters and windows.

Reuse requires the same request, source, cutoff, SQL and bound values.
It covers up to four scans, each with at most 4,096 numeric samples or
64 KiB of snapshot text. Service calls and commits clear the scans.
Native SQL reductions and strict freshness checks run separately.

On Unix, check `codel daemon status` for active and queued work, worker
and queue limits, completed jobs, errors, rejections and reply failures.
`expired` counts incomplete frames and jobs that expire in the queue.
The client has a 60-second deadline including up to five seconds to connect
or start a daemon. Losing a reply leaves the execution outcome unknown.
Check for committed State before retrying.

### File bindings

The binding suite builds the native library with `remote-files`. Its
[file checks](../../tests/runtime/files.py) use temporary files and a loopback HTTP
fixture for S3, GCS and OSS. No cloud account is needed. For a live SFTP
or HDFS check, provide a read-only test file containing exactly `[1]`
without a newline. Configure the [host connection](../runtime/connectors.md#file-locations)
and set `CODEL_TEST_SFTP_URI` or `CODEL_TEST_HDFS_URI` to the file URI.
The test checks the SHA-256 and both a hit and a miss.

To exercise the model workers with the same loopback fixture, run
`tests/runtime/models.py` with the built FFI, Python SDK, NumPy, LightGBM
and XGBoost available.

## Business cases

The [four domain policies](../examples.md#domain-policies) share a
[runner](../../examples/test/run.py) with the binding tests. From the repository
root, run `python3 -B examples/test/run.py test` for the 104 local cases. SQLite supplies Feature data.
The loopback HTTP server handles Service and Model calls.
Run `python3 -B tests/runtime/example_databases.py` with Docker and `psql`
to include the other eight cases. The [database setup](../../tests/runtime/example_databases.py)
creates temporary instances and removes them on exit.

[The matrix runner](../../tests/matrix.rs) loads the policy and input contract from
[examples](../../examples/). It runs the original request, then applies each
named change to a fresh copy. It also checks missing, mistyped and unmatched
routing fields for each policy. The Fraud Registry routes other event types to `unhandled_event` only for
`payment.decide` requests with the required facts.

| Domain | Fact-only variations | Provider-backed variations |
|---|---:|---:|
| [Risk](../../tests/data/risk.json) | 13 | 28 |
| [Fraud](../../tests/data/fraud.json) | 15 | 28 |
| [Security](../../tests/data/security.json) | 9 | 20 |
| [Agent governance](../../tests/data/agent-governance.json) | 21 | 26 |

For fact-only decisions, each domain file is keyed by example directory.
Add a unique `name`, a nested `changes` object and an independently specified
`expected` decision. Use existing fact names. Arrays replace the original array.

For external resources, put responses, ordered provider calls and named
cases in the example's [fixture suite](../examples.md#run-the-examples-locally).
The matrix covers 27 baseline decisions and 160 named variations.
The separate [quota suite](../../examples/test/agent-governance/fixtures.json)
checks the first and last authorizations, exhaustion, conflicting writes
and provider failures. The [SQLite seed tests](../../tests/runtime/test_example_seed.py)
distinguish a budget without holds from a missing budget. The
[SDK tests](../../packages/codel-sdk-rust/tests/scenarios.rs) replay the provider
cases, including the separate payment preparation stage. The
[CLI tests](../../packages/codel-cli/tests/fixtures.rs) exercise all 27 scenarios
without live bindings. They resolve each domain independently and check
the resource kinds, step types, Feature methods, List and Ruleset modes,
State writes, outcomes, reason visibility and all four combinations of
Action destinations and arguments. Simulations check that parameterless
destinations receive an empty argument map and local intents have no delivery plan. A declaration in another domain cannot satisfy these checks.

## Database and provider cases

Every database test starts with its own in-memory [SQLite fixture](../../tests/data/fixtures.sql).
The [test provider](../../tests/support/db.rs) shares it across requests within that test.
The default evaluation time is 2026-01-01 00:00 UTC.

| Suite | What it verifies |
|---|---|
| [Payments](../../tests/payments.rs) | Both Registry entries, the host mapping, all nine aggregates, late arrivals, missing averages, List membership, loyalty thresholds, Service mapping and failure handling |
| [Case review](../../tests/cases.rs) | [Review policy](../../tests/policies/case-review/registry.yaml), 24-hour escalation, the third submission, isolated case IDs, stale revisions, competing writers and transaction rollback |
| [Knowledge ingestion](../../tests/ingestion.rs) | Service scan and Graph coverage, Model short-circuiting, consecutive flags, counter reset, numeric overflow, call budgets and unknown commit outcomes |
| [Policy contracts](../../tests/contracts.rs) | Invalid source edits, import boundaries, changed policies and altered replay records |

SQLite supplies visible history, profile values, lists and versioned State.
The engine evaluates filters, windows, aggregates and expressions. The test
provider compares State baselines and commits the whole batch in a transaction.
The concurrency test coordinates two SDK requests before serializing their
transactions on a shared connection. It tests conflict handling within one process.

Service, Model and Graph use in-process responses. Fault cases
inject errors at the SDK provider boundary. They do not contact external
services or test network transports. The [shared runner](../../tests/support/mod.rs)
serializes the record and replays it without a live provider. State tests
check the database after replay to catch duplicate writes.

## Engine benchmark

Run `cargo bench --locked -p codel-tests --bench engine` on an idle machine.
CSV columns report compile time, single-thread request latency percentiles in
nanoseconds and throughput with four threads sharing immutable policies.
For the 10,000-rule workload each iteration runs four independent 2,500-rule
roots. A single expanded root is limited to 4,096 nodes by Codel 0.1.
Compilation includes source decoding and validation. The first compile also
initializes the schema validators. Warm runs exclude compilation and disk I/O.
Compare multiple runs on the same machine. HTTP transport and external calls
need separate measurements.

`language.rs` uses deterministic expression and source mutation cases. Reproduce
a failure with `cargo test -p codel-tests language --locked`.

## Provider and binding benchmarks

Run these commands from the repository root after installing the Node
SDK's local dependencies. The Python and Node programs use the same
case review request as Rust with two State reads and one simulated commit.
No network or database access is timed.

```sh
cargo bench --locked -p codel-tests --bench host
cargo build --locked --release -p codel-ffi
ext=so
if [ "$(uname)" = Darwin ]; then ext=dylib; fi
export CODEL_LIBRARY="$PWD/target/release/libcodel_ffi.$ext"
PYTHONPATH=packages/codel-sdk-python python3 tests/benches/bindings.py
node tests/benches/bindings.js
```

Each percentile row reports single-request P50/P95/P99 in nanoseconds after 100
warmups and 1000 measured runs. The ctypes row uses a pre-encoded request
and fixed replies. It still includes the C boundary, callback crossings
and JSON response decoding. The async rows include scheduler costs.
Replay verifies a full record. Historical diff also evaluates the candidate.
The Python benchmark also times 80 independent requests with a simulated
1 ms delay per provider call at concurrency 1 and 8. This measures scheduling
across requests. Profile your connector separately to estimate production latency.

## Performance

The Rust engine evaluates a compiled policy in process. The following results
are medians of three runs of the [v0.1.0 benchmark](https://github.com/corintai/Codel/blob/v0.1.0/tests/benches/engine.rs)
on an Apple M4 (10 CPU cores, 16 GB RAM), macOS 26.7.3, Rust 1.97.1.

| Threshold rules | p50 latency | p95 latency | p99 latency | Evaluations/s, 4 workers |
|---:|---:|---:|---:|---:|
| 1 | 0.75 µs | 0.79 µs | 0.83 µs | 3,110,037 |
| 100 | 11.83 µs | 12.04 µs | 14.96 µs | 312,372 |
| 1,000 | 146.75 µs | 156.29 µs | 169.79 µs | 25,435 |

Each request evaluates every rule against one numeric fact. Latency was
measured on one thread after warm-up. Throughput was measured separately
with four threads sharing the compiled policy. Each run sampled 10,000,
1,000 and 100 requests respectively for the three latency rows. The table
excludes compilation, tracing, HTTP and external calls.

- **Recording and replay data.** Enabling trace recording for 100 rules
  raised p50 latency to 83.5 µs and yielded 42,412 evaluations/s.
- **Larger workloads.** One iteration across four independent 2,500-rule
  policies took 1.72 ms at p50 with recording off. Four workers completed
  2,265 such iterations/s.

Run the [benchmark](#engine-benchmark) from the repository root.
Use the `v0.1.0` tag to reproduce the workload above.

```sh
cargo bench --locked -p codel-tests --bench engine
```

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-19 | Collect test commands and the versioned benchmark results. |
