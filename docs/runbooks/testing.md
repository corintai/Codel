# Codel tests and benchmarks

To explore a decision or change an input, use the [interactive quickstart](../guides/quickstart.md).
Use the suites below to verify changes and collect test reports.

## Choose a suite

Run [the test entry point](../../scripts/test.sh) with Bash, Python 3.11+
and stable Rust. Run `./scripts/test.sh` in a terminal. Press Enter to
start Quick Test immediately, or select a number from the menu.

| Option | What it runs |
|---|---|
| 1. Quick Test | `fast` |
| 2. Business Scenarios | `scenario` for selected groups, a domain or all domains |
| 3. Core Validation | `full` |
| 4. Integration Tests | `integration` |
| 5. Advanced Tests | `consistency`, `matrix`, `fuzz`, `agent`, `stress`, `bench` or `release` |
| 6. Run All Tests | `all`, with explicit confirmation |

Select business groups by comma-separated numbers. Use `*` for all groups
or domains, `0` to go back and `q` to quit. At the command preview, press
`p` to print the plan and exit. The estimate uses the median of up to five
recent successful local runs for the same selection and platform.

Interactive runs check prerequisites before starting. If a tool is missing,
press `r` to recheck after installing it. After a failed run, press `r` to
retry failed and blocked checks along with any reports that depend on them.
Each check runs its entire command. Earlier results stay in `attempt-N/`
under the report directory. Source changes require a new run.

Supply a mode for CI or redirected input. An explicit mode bypasses the
menu. Add `--list` to inspect the commands without running them.
The default report directory is a fresh directory under `dist/acceptance/`.
Use `--output PATH` to select a new or empty directory.

```sh
./scripts/test.sh fast
./scripts/test.sh scenario --domain risk --group underwrite --group pricing
./scripts/test.sh full
./scripts/test.sh integration --list
```

| Mode | Scope |
|---|---|
| `fast` | Scenario tests with SQLite, Python tooling tests, version and static mapping checks |
| `scenario` | [Business cases](#business-cases) for all domains or selected groups |
| `full` | Push and PR checks including formatting, Clippy, SDK without runtime, all workspace features, JSON insertion order, docs, Quickstart, reference tasks and [observed semantic coverage](semantic-coverage.md) |
| `integration` | Four SDKs, real databases, all business cases, State contention, HTTP and local models, files, Kafka, RabbitMQ and delivery recovery |
| `consistency` | SQLite, PostgreSQL, MySQL, ClickHouse and RisingWave against raw rows and expected results for all nine aggregates |
| `matrix` | Check [rule mappings](semantic-coverage.md) for drift without claiming test execution |
| `fuzz` | Deterministic language properties, expression and JSON mutation, YAML corruption and replay |
| `agent` | [Reference tasks and negative controls](agent-benchmark.md), without model calls |
| `stress` | Isolated daemon, concurrent requests, atomic policy replacement and in-flight restarts |
| `bench` | Engine and host benchmarks plus Python and Node timings |
| `release` | Build, install and test local packages on the current platform without publishing |
| `all` | Full, integration (including consistency), stress, bench and release. The workspace includes the fuzz cases. |

## Prerequisites

Install rustfmt and Clippy for `full`. Integration needs Docker, `psql`, Go 1.23,
Node 22, JDK 17 and Maven. Run the npm setup below for integration or bench.
Use a virtual environment for model workers. Python isolated mode ignores
user site packages. Install OpenMP if the native libraries require it.

```sh
npm ci --prefix packages/codel-sdk-typescript
python3 -m venv dist/model-env
dist/model-env/bin/python -m pip install numpy lightgbm xgboost
export CODEL_MODEL_PYTHON="$PWD/dist/model-env/bin/python"
./scripts/test.sh integration
```

Use temporary databases only. The integration runner creates and removes
its own containers. Both business scenarios and SQL consistency tests run
disposable RisingWave instances in memory to avoid starting a disk compactor
on small Docker VMs. For the optional live SFTP and HDFS probes, follow
[File resources](#file-resources) and pass `--require-live-files` to make both
mandatory. Release checks need npm, pip and Python venv support, plus
auditwheel and patchelf on Linux. The [acceptance workflow](../../.github/workflows/acceptance.yml)
runs the integration and stress suites daily. Manual runs also rehearse
packages on macOS and Linux, each on ARM64 and x64.

## Verification

Inspect `report.md` or `report.json` and the individual logs. A failure or a
blocked prerequisite exits nonzero. An unconfigured optional file backend
is marked `skipped`. A blocked or required missing check is `not_covered`.
The report records the commands, fuzz seed and case count. A source
fingerprint covers tracked files and new nonignored files outside the
report directory. Changes between the initial and final snapshots fail the run.
A failed workspace still produces a matrix of observed and missing tests.
CI includes filtered failure diagnostics and omits raw process logs.
If the upgrade fixture cannot start, check the OS error number and kind
in the diagnostic file. The test retries a busy process launch up to
three times. It never repeats an upgrade after the child starts.

Counts refer to checks in the selected mode. The workspace's ignored
external SQL test runs separately for each server in `consistency` and
`integration`. Keep local logs private. They can contain fixture locations.

```sh
CODEL_FUZZ_SEED=42 CODEL_FUZZ_CASES=2000 ./scripts/test.sh fuzz
./scripts/test.sh stress --rounds 30 --concurrency 16 --restart-every 1
./scripts/test.sh stress --seconds 28800 --restart-every 0
./scripts/test.sh bench --output dist/baseline
./scripts/test.sh bench --baseline dist/baseline/performance.json
```

Stress defaults to six rounds of eight clients with a restart every second
round. Use zero for a single daemon. Review `stress.json` for RSS, threads,
file descriptors and client latency. Latency includes process startup and
the deliberate 150 ms delay during handoff. Each daemon gets a fresh
baseline after its first completed workload. Three consecutive increases
in descriptors or threads fail the check. Growth above `--max-fd-growth`
(default 8) or `--max-thread-growth` (default 4) also fails. Allow at least
four rounds between restarts to observe sustained growth.

The engine benchmark compares medians from three runs. Compare results on an
idle, unchanged host. Add `--tolerance-percent N` only when a regression
budget has been set. The comparison checks the host, compiler and workload.
Keep historical reports from multiple commits to track changes.

## Scenario tests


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

Keep project documentation in `docs/`. The root `README.md` and `AGENTS.md`
are entry points. The language reference stays in `spec/` and the offline
toolkit in `skills/`. The check scans tracked and unignored files, including
Markdown variants, reStructuredText and AsciiDoc. Add new
[package descriptions](releasing.md#package-readmes) to the Git index.

Use Git history for superseded proposals. The checker rejects a top-level
`archive` directory under `docs/`, regardless of capitalization or file type.
Link to the current design or acceptance criteria instead.

Stage removals as well as additions. The checker matches GitHub file,
directory and raw links for this repository's `main` or `HEAD` against
case-sensitive paths in the Git index. It rejects online links in offline
exports, checks distribution links in their installed layout, compares commands with CLI
help and validates resource configuration examples and equivalence between Risk resources and their on-demand export.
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

### File resources

The binding suite builds the full native library by default. Its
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

Run `./scripts/test.sh scenario` for all 118 cases. This is equivalent to
`./scripts/test.sh scenario --docker`. Limit the run with
`--domain risk`, `fraud`, `security` or `agent-governance`. Repeat `--group`
with the pipeline IDs shown in parentheses in the menu. The original
scenario titles are also accepted for existing scripts. Groups run in file
order to preserve shared counters. Groups marked `SQL`, `Docker` or `Neo4j` use disposable Docker containers by default.
Only selected providers start. Only PostgreSQL and RisingWave need `psql`.
Local groups require neither. Neo4j, Redis and ClickHouse always use isolated Docker containers,
including with `--configured`. The integration suite separately tests graph
traversal, data replacement, interruption and cleanup.

To use your own test servers, press `c` at the command preview. The menu
prompts for missing [test database configuration](../guides/quickstart.md#test-database-configuration)
with hidden input. The runner creates a separate database, loads the
fixtures and removes the database on exit. For automation, supply the
variables in the environment and use `./scripts/test.sh scenario --configured`.
The runner checks client tools and unsupported PostgreSQL TLS settings
before prompting. Missing variables stop automation before the build.

The [four domain policies](../examples.md#domain-policies) share a
[runner](../../examples/test/run.py) with the binding tests. From the repository
root, run `python3 -B examples/test/run.py test` for the 80 local cases. SQLite supplies Feature data.
The loopback HTTP server handles Service and Model calls.
Run `python3 -B tests/runtime/example_databases.py` with Docker and `psql`
to include the other 38 cases. The [database setup](../../examples/test/scenario_databases.py)
creates temporary instances and removes them on exit. The test runner
forwards cancellation to the active process group, waits for the job to
clean up and stops any remaining processes in that group. A second
interrupt during cleanup does not terminate it early. A forced kill or
unreachable server may leave resources. Check the reported ID and
ownership before manual cleanup. If a test and cleanup both fail,
look for both errors in the job log.

[The matrix runner](../../tests/matrix.rs) loads the policy and input contract from
[examples](../../examples/). It runs the original request, then applies each
named change to a fresh copy. It also checks missing, mistyped and unmatched
routing fields for each policy. The Fraud Registry routes other event types to `unhandled_event` only for
`payment.decide` requests with the required facts.

Run `python3 -B examples/test/inventory.py` to regenerate the table. The
runtime tests compare it with the checked-in copy. Local, Neo4j, Redis and SQL
sum to the live case count. Baselines count first-level offline scenario
directories. Comparisons reuse named variations for single-case groups.

| Domain | Groups | Local | Neo4j | Redis | SQL | Baselines | Fact variants | Provider variants | Comparisons |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| [risk](../../examples/test/risk/cases.json) | 12 | 28 | 6 | 0 | 3 | 7 | 13 | 39 | 5 |
| [fraud](../../examples/test/fraud/cases.json) | 16 | 23 | 12 | 3 | 8 | 10 | 15 | 46 | 5 |
| [security](../../examples/test/security/cases.json) | 6 | 9 | 5 | 0 | 0 | 5 | 10 | 33 | 3 |
| [agent-governance](../../examples/test/agent-governance/cases.json) | 10 | 20 | 1 | 0 | 0 | 9 | 21 | 48 | 6 |
| Total | 44 | 80 | 24 | 3 | 11 | 31 | 59 | 166 | 19 |

`./scripts/test.sh scenario` writes `scenarios.json` next to the report.
For a local run use `python3 -B examples/test/run.py test --coverage coverage.json`.
Each group lists declared top-level steps, direct dependencies, executed
and explicitly skipped steps, unreached steps and missing decision rows.
A step may run in one case and be skipped in another. Nested rows use
their own paths. Each case lists calls and the fields actually asserted.
The report excludes payloads and credentials. It complements the
[Spec semantic matrix](semantic-coverage.md) and the offline fixture suites.

Actions and reasons are exact ordered lists. Omission expects an empty list.
Only listed `set` fields are compared. `models` checks ordered model IDs,
arguments and predictions. `writes` checks committed State IDs, keys and
values. Omission forbids calls or writes respectively. Full groups also
check consecutive reviews, resets and task isolation against SQLite.
The report lists these extra requests under `state_probes`. They contribute
to step and row coverage and stay separate from the numbered stories.

For fact-only decisions, each domain file is keyed by example directory.
Add a unique `name`, a nested `changes` object and an independently specified
`expected` decision. Use existing fact names. Arrays replace the original array.

For external resources, put responses, ordered provider calls and named
cases in the example's [fixture suite](../examples.md#run-the-examples-locally).
The matrix covers 31 baseline decisions and 225 named variations.
The domain-root [refund case](../../examples/test/fraud/fixtures.json)
and four [payment preparation variants](../../examples/test/fraud/payment/online/fixtures.json)
run outside that count.
The separate [quota suite](../../examples/test/agent-governance/fixtures.json)
checks the first and last authorizations, exhaustion, conflicting writes
and provider failures. The [SQLite seed tests](../../tests/runtime/test_example_seed.py)
distinguish a budget without holds from a missing budget. The
[SDK tests](../../packages/codel-sdk-rust/tests/scenarios.rs) replay the provider
cases, including the separate payment preparation stage. The
[CLI tests](../../packages/codel-cli/tests/fixtures.rs) exercise all 31 scenarios
without live resources. They resolve each domain independently and check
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
| 2026-12-21 | Explain documentation locations and package link checks. |
| 2026-12-20 | Add the interactive menu, scenario selection, test modes, coverage evidence, packaging and stability checks. |
| 2026-12-19 | Collect test commands and the versioned benchmark results. |
