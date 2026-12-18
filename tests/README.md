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
[shared expectations](bindings/expected.json). Each binding replays all
four numeric records and checks the full decision, including the maximum
exact integer. The suite also checks overlapping calls, the failing batch
index and a lost commit acknowledgement without a second write.

### File bindings

The binding suite builds the native library with `remote-files`. Its
[file checks](runtime/files.py) use temporary files and a loopback HTTP
fixture for S3, GCS and OSS. No cloud account is needed. For a live SFTP
or HDFS check, provide a read-only test file containing exactly `[1]`
without a newline. Configure the [host connection](../packages/codel-runtime/README.md#file-locations)
and set `CODEL_TEST_SFTP_URI` or `CODEL_TEST_HDFS_URI` to the file URI.
The test checks the SHA-256 and both a hit and a miss.

To exercise the model workers with the same loopback fixture, run
`tests/runtime/models.py` with the built FFI, Python SDK, NumPy, LightGBM
and XGBoost available.

## Business cases

The [four domain policies](../docs/examples.md#domain-policies) share a
[runner](../examples/test/run.py) with the binding tests. From the repository
root, run `python3 -B examples/test/run.py test` for the 104 local cases. SQLite supplies Feature data.
The loopback HTTP server handles Service and Model calls.
Run `python3 -B tests/runtime/example_databases.py` with Docker and `psql`
to include the other eight cases. The [database setup](runtime/example_databases.py)
creates temporary instances and removes them on exit.

[The matrix runner](matrix.rs) loads the policy and input contract from
[examples](../examples/). It runs the original request, then applies each
named change to a fresh copy. It also checks missing, mistyped and unmatched
routing fields for each policy. The Fraud Registry routes other event types to `unhandled_event` only for
`payment.decide` requests with the required facts.

| Domain | Fact-only variations | Provider-backed variations |
|---|---:|---:|
| [Risk](data/risk.json) | 13 | 28 |
| [Fraud](data/fraud.json) | 15 | 28 |
| [Security](data/security.json) | 9 | 20 |
| [Agent governance](data/agent-governance.json) | 21 | 26 |

For fact-only decisions, each domain file is keyed by example directory.
Add a unique `name`, a nested `changes` object and an independently specified
`expected` decision. Use existing fact names. Arrays replace the original array.

For external resources, put responses, ordered provider calls and named
cases in the example's [fixture suite](../docs/examples.md#run-the-examples-locally).
The matrix covers 27 baseline decisions and 160 named variations.
The separate [quota suite](../examples/test/agent-governance/fixtures.json)
checks the first and last authorizations, exhaustion, conflicting writes
and provider failures. The [SQLite seed tests](runtime/test_example_seed.py)
distinguish a budget without holds from a missing budget. The
[SDK tests](../packages/codel-sdk-rust/tests/scenarios.rs) replay the provider
cases, including the separate payment preparation stage. The
[CLI tests](../packages/codel-cli/tests/fixtures.rs) exercise all 27 scenarios
without live bindings. They resolve each domain independently and check
the resource kinds, step types, Feature methods, List and Ruleset modes,
State writes, outcomes, reason visibility and all four combinations of
Action destinations and arguments. Simulations check that parameterless
destinations receive an empty argument map and local intents have no delivery plan. A declaration in another domain cannot satisfy these checks.

## Database and provider cases

Every database test starts with its own in-memory [SQLite fixture](data/fixtures.sql).
The [test provider](support/db.rs) shares it across requests within that test.
The default evaluation time is 2026-01-01 00:00 UTC.

| Suite | What it verifies |
|---|---|
| [Payments](payments.rs) | Both Registry entries, the host mapping, all nine aggregates, late arrivals, missing averages, List membership, loyalty thresholds, Service mapping and failure handling |
| [Case review](cases.rs) | [Review policy](policies/case-review/registry.yaml), 24-hour escalation, the third submission, isolated case IDs, stale revisions, competing writers and transaction rollback |
| [Knowledge ingestion](ingestion.rs) | Service scan and Graph coverage, Model short-circuiting, consecutive flags, counter reset, numeric overflow, call budgets and unknown commit outcomes |
| [Policy contracts](contracts.rs) | Invalid source edits, import boundaries, changed policies and altered replay records |

SQLite supplies visible history, profile values, lists and versioned State.
The engine evaluates filters, windows, aggregates and expressions. The test
provider compares State baselines and commits the whole batch in a transaction.
The concurrency test coordinates two SDK requests before serializing their
transactions on a shared connection. It tests conflict handling within one process.

Service, Model and Graph use in-process responses. Fault cases
inject errors at the SDK provider boundary. They do not contact external
services or test network transports. The [shared runner](support/mod.rs)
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
