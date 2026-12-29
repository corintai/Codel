# Explore a Codel decision

## Audience

For Playground, use the installed CLI. For the terminal scripts and
[example policies](../examples.md) from a checkout, use Bash and Python 3.11+. Building the CLI from source also requires
stable Rust with Cargo. The first build may need network access.

## Feature Overview

[Quickstart](../../quickstart.sh) runs the CLI against synthetic requests.
Explore credit risk, fraud prevention, data security or agent governance.
The English menus show what each scenario checks and which Pipeline runs.

## Codel Playground

Start with `codel playground --examples` to browse all 118 cases.
Standard runs 80 cases locally and replays all 118. For a live Docker case,
choose **Upgrade to run** and confirm **Upgrade and run** on a supported
[installation](../cli/README.md#upgrade). Full reconnects automatically
and runs the request. You can cancel and select **Replay case**.
Edit the request and select **Run locally** or **Run with Docker** as shown for that scenario. To try a temporary change,
choose **View policy** beside the scenario, then **Edit**. Open **Compare** for regression
tests and patches. **Get code** downloads a replayable project. Treat downloads
and the launch URL as private. Stop the server with Ctrl+C.

To use your own files, run `codel playground` in a policy directory or
repository. Try `codel playground --export-examples my-lab`, change to
`my-lab` and run the same command. See [offline project loading](../cli/README.md#offline-playground)
for file conventions and limits. No external providers or actions run.

### Simulate with test services

The built-in examples simulate with fresh data by default. Rust prepares
temporary data and runs HTTP mocks. The native binary needs no checkout,
Python, npm or Node.js. **Replay case** uses the bundled recording instead.
After editing a request or policy, choose **Use recorded data** for a frozen
simulation. **Run history → Replay** reproduces the saved input, policy
and observations and verifies the decision. No replay sends actions.
To prevent all live runs, start with `codel playground --examples --offline`.

Use the private launch URL printed in the terminal. English is the default.
The language menu remembers your choice of English or Simplified Chinese
in this browser. Use the theme menu to switch between **Light**, **Dark**
and **System**. The default follows the system appearance. Both settings
also update other open Playground tabs on the same origin.

Select the book icon next to the scenario title to open **Scenario guide**.
It explains what to try, links to the registry and pipeline, lists the original
expected decisions and points to the relevant language reference. In the policy drawer,
select **Syntax** to open the specification for the current file.

The page starts by running **Low debt burden**. Follow the three tips to
change the installment, run again and inspect the comparison at 60%.
You can dismiss the tips and reopen them in the first scenario's guide. Change
`installment` from `1000` to `4000`, select **Run locally**, then open
**Compare** to see where the trace diverges.

Inspect the last run or try a different input.

- **Trace** shows each row the engine tried, in evaluation order. Only
  **Registry** starts collapsed. Select a row number to open the policy.
  The selected row shows the decision, output fields and actions.
  For **One yuan above 40%**, the first three rows miss. The first condition in
  row 4 is true, so `any` skips the credit score check. The trace marks
  that check as skipped within its group. **Filter** narrows the tree by
  expression, scope and result.
- **What-if** in the Decision header starts with the last run. In **Low debt burden**, leave the
  original installment at 1000 and change income from 10000 to 5000.
  The debt ratio reaches 60% and the decision changes to declined.
  **Find boundaries** samples the range and narrows intervals where
  outcomes differ. It can miss changes between samples. Local runs
  and reusable Docker sessions preview automatically. One-shot Docker
  runs require **Preview**. Previews have independent State, send no
  actions and leave history unchanged. **Apply to editor** copies the
  modified request. Select **Run locally** to run it normally.

Select the file icon beside a scenario in **Scenarios** to open its policy
in a right-hand drawer. The current scenario's icon stays visible. When the
sidebar is hidden, you can also open the pipeline link in **Scenario guide**.
For example, select `feature.max_days_late` to open its definition in
`features/repayment.yaml`. Select the count beside the definition to find
its uses. Follow `loan_repayments` to the catalog and select the source
name there to see its binding. Select `repayments` to preview up to 20
synthetic rows. The preview uses a fresh sample database. Binding previews
omit connection settings and credentials.

Search by file or symbol and press Enter to jump to the first match.
Use Alt+Left and Alt+Right to revisit locations. Drag the drawer and
file tree edges to resize them. The browser remembers those widths.
To preview another scenario without replacing the current request, use
the file icon next to its name in the scenario list. Select the scenario
name in the drawer to load it. Escape closes the drawer and returns focus
to the control that opened it.

On desktop, hover over the scenario divider or focus it with Tab to
reveal the collapse button. Drag the divider or use the arrow keys to
resize the directory. Double-click or press Enter to reset its width.
On smaller screens, **Scenarios** opens the directory on demand.

Search by English or Chinese name in either language, or search for an
outcome such as `REVIEW`. Select a matching case to load its request.
In the JSON editor, press Command+Enter on macOS or Ctrl+Enter on Linux
to run it. **Overview** shows the outcome, output fields and action statuses.
Select an action to jump to its parameters and delivery details in **Actions**.
In **Trace**, select a decision row, rule, step or action to open its source.
**Trace** groups events by scope, shows comparison operands and lists skipped
conditions. **Response** shows the
[Codel decision response](../cli/backtesting.md#decision-response).
Copy it to inspect the execution ID, decision and trace. **Download run** also saves
the private recording, including inputs and provider observations.

**Get code** offers copyable CLI, Python and TypeScript examples.
After a successful run select **Download project**. Playground checks
that a fresh offline replay of the exported policy matches the record.
Unzip the archive and run `sh replay.sh` with the matching Codel CLI, or
follow its [README](playground-export.md) to use an SDK. The example uses the domain's policy files,
a projected catalog and recorded observations, including responses from
Docker services. It needs no live resources, external services or Kafka
delivery. If you edit the request in the browser, run it again to update
the export. A change to the policy on disk can also require a new run.

**Compare** shows changed request and output fields alongside the first
different trace event. You can export the current case even after one run.
In **Compare** or after a **What-if** preview, choose **Export test case**.
**Basic checks** verify the outcome, output fields and required actions.
**Strict checks** compare the full decision, rule events and resource calls.
Choose **Download ZIP** to save the current request, assertions and recorded
responses. Follow the archive's `README.md` to run [`codel verify`](../cli/agent-tools.md#bounded-verification)
offline against your policy.

The fixture format accepts one response per call key. When the same operation
returns different replies, as in `beneficiary-verification-offline`, the
dialog offers ordered replay. The ZIP contains the request, observations and
instructions for running `codel explain` offline.

All 44 scenarios appear in one library. Of the 118 cases, 80 run locally
and preview actions. The remaining 38 are marked **Docker** because they
use MySQL, PostgreSQL, RisingWave, Neo4j, Redis or ClickHouse.
Playground selects the environment for each scenario. Switching back to
a local case restores **Run locally**, even during an active Docker session.
Selecting a case never starts a container. **Run with Docker**, **Check all** and
fresh previews start the required services on demand. **Replay case** and
**Replay all** work without Docker. Search and resource filters include all
providers and nested calls. Try searching for `Neo4j`.
The **Resources** tab in a decision shows the features evaluated and calls recorded in the
actual execution. Select a binding or provider to inspect its declaration.

Open **Resources** in the top navigation to browse providers across all
four domains. Search for Redis, change the score for `DEV-92B7F1` to 90,
choose **Save test data**, then open **Device score at 79** and run it. Review
replaces the usual pass. **Reset defaults** restores this provider's
values. These controls modify named synthetic inputs for SQLite, Redis,
ClickHouse, Neo4j, MySQL, PostgreSQL and RisingWave. Changing a database
fixture can replace its container. Schema and original sample previews
remain unchanged. An edited row pauses the original expectation check
when a step reads it, including earlier steps that prepare State.
Unrelated cases keep their checks. History restores the values saved
with each run.

The loopback server builds the CLI on startup and invokes
`codel explain --no-daemon --response --profile --facts /dev/stdin` with the selected
example policy and test resource configuration. It sends the request on stdin and reads
the response and recording from stdout or diagnostics from stderr. Each run has a temporary
Codel home, SQLite files and a local mock.
Stateful scenarios replay preceding cases in order. Only the edited step
skips the example checks. Edits leave the repository untouched.

Under **Fraud Prevention**, search for **Redis** to look up a device
risk score. Keep the user fixed and compare `DEV-92B7F1` (79 points),
`DEV-3A65C8` (80 points) and `DEV-06D9E2` (no score). Review starts
at 80. A missing score puts the sign-in on hold. Search for **ClickHouse**
and compare customers `CUST-70431`, `CUST-92816` and `CUST-65297`.
They have two, three and zero prior refund requests in the last hour.
The third prior request triggers review of the pending refund.

For Docker cases, install the Docker CLI. The Rust simulator initializes
PostgreSQL and RisingWave directly, so the host needs no `psql`. On macOS,
use a running local Docker engine or install Colima. The first request
that needs a container starts the default Colima profile if necessary.
On Linux start the local Docker Engine at `/var/run/docker.sock`.
The server accepts one Docker run at a time. It pulls missing images,
starts only the required services on loopback ports and loads synthetic
data. Open the service name under **Containers** to see startup and
cleanup times. Runs with no external dependencies need no containers.

Search for **Update for an external recipient**, select it and choose
**Test delivery locally**. The CLI evaluates the selected request once
and dispatches its actions to isolated local receivers. Earlier steps
only prepare State.
Playground consumes the message from the temporary
Kafka broker and compares the key, execution ID, action and parameters
with the receipt and expected payload. Expand **Consumed message** to
inspect the event on `agent.disclosure.review`. Companion HTTP deliveries
go to the local mock. Other actions are only shown in the decision.

**Reuse in this tab** keeps up to three service containers by default.
Choose **Clean up after run** for single-use containers. The least recently used service
is removed when a fourth is needed. Two tabs can retain sessions at once.
Playground checks container identity and loopback connectivity before reuse.
It replaces stopped containers and retries failed startup once. It never
automatically repeats a dispatch after an uncertain delivery.
Every run still starts with fresh SQLite State. Kafka verification reads
each topic from its next offset. Use **End session** to release containers
and anonymous volumes. Closing the page requests cleanup. The server
also cleans up after ten idle minutes or when stopped normally. Viewing
status leaves the idle timer unchanged. Colima, cached images and other
containers remain available. Run `CODEL_WEB_DOCKER_TEST=1 npm --prefix web test` to check
all cases and the edited transfer and failure paths with real containers.

The history icon opens **Run history** with the latest 20 runs.
Refreshing clears edits and history by default. Choose **Keep in this tab** to restore your request, test data
and history from browser session storage on reload. Restoring a run only
displays the saved result. It never starts containers or resends actions.
Choose **Clear on refresh** to remove the saved copy.
Timestamps use your browser's local time zone. Clearing history
asks for confirmation and keeps the current request and result open.
Downloaded records include requests and resource responses. Use
synthetic data. Press Ctrl-C in the terminal to stop the app.

To reuse a CLI built from this checkout and select another port, run
`./target/debug/codel playground --examples --port 4180`.
Run `npm --prefix web run design:check` for the shared control, theme and
date format checks. Run `npm --prefix web test` for the complete suite,
including integration tests against the CLI.

### Develop the Playground

Use Node.js 22.13 or later, npm and stable Rust with Cargo. From the repository
root, install dependencies once and again when the lockfile changes.

```sh
npm --prefix web ci
npm --prefix web run dev
```

The command builds the debug CLI from this checkout, starts the built-in
examples on a free loopback port and opens Vite at `127.0.0.1:3200` or the
next available port. Standalone `codel playground` defaults to 3220.
Use `npm --prefix web run dev -- --no-open` to print the private development
link without opening a tab. Use the full link to start a new browser session.
Press Ctrl+C to stop Vite and the Rust backend.

- Save CSS or a React component under `web/src/` to see changes in the
  browser. React Fast Refresh can preserve component state. Changes to
  the entry point or modules with mixed exports can reload the page.
- Saving Rust sources in workspace packages triggers a Cargo rebuild.
  The current backend stays up if the build fails. After a successful
  restart the page reloads and the new backend starts with empty run history.
  Save drafts and export runs you want to keep before changing Rust.
- The examples come from the CLI's embedded assets. To update those assets
  after editing example files, run `npm --prefix web run build` and
  `python3 scripts/bundle_playground.py`, then restart the development command.
  Frontend edits alone need no bundling or global CLI installation.

## Steps

1. From the repository root, run `./quickstart.sh`. Press Enter twice for
   **Credit Risk → Loan affordability check**. The CLI builds on first use.
2. Compare the cases. At 40% debt to income, the application gets
   `APPROVE`. At 40.01% it gets `REVIEW`.
3. Press Enter for **Low debt burden**. Press `e`, select `installment`
   and enter `4000`. With existing payments of 2000 and income of 10000,
   debt reaches 60%. The decision changes from `APPROVE` to `DECLINE`
   with reason `DEBT_BURDEN`.
4. Press `t` for the trace and observations or `p` for the original
   [Pipeline YAML](../../examples/policies/risk/pipelines/underwrite.yaml).
   Use `0` to go back and `q` to quit.

Choose `a` in a domain to run its scenarios or `5` on the main menu
to run all available scenarios. Pick a single scenario to edit its cases.
Press Enter in a domain to open its recommended local comparison.

| Question | Run from the checkout | Change to try |
|---|---|---|
| Can I afford the installment? | `./quickstart.sh -p risk --group underwrite` | With monthly debt of 2,000 and income of 10,000 CNY, try 2,000, 2,001 and 4,000. |
| Can this order be refunded? | `./quickstart.sh -p fraud --group refund` | Compare 600 with 601 CNY and change the refund destination. |
| May this device export data? | `./quickstart.sh -p security --group export_data` | Compare the masking and audit actions with device verification. |
| Can the agent reserve another call? | `./quickstart.sh -p agent-governance --group quota` | Watch the count move from 0 to 1 to 2 and stay at 2 on the third request. |

Each single-case group shows a named **offline comparison** with changed facts
or provider responses and its expected decision. This preview links to the
existing fixture or fact variation. It adds no live requests to the group.
The [matrix tests](../runbooks/testing.md#business-cases) execute the variations.

To run one scenario without the menu, specify the domain and Pipeline.
Add `--case` to replay the steps through one case. For scripts, use the
stable case `id` in the [domain inventory](../runbooks/testing.md#business-cases).
Display names still work. For renewal, use `--case missing-payroll` or
`--case missing-guarantor-consent`.

```sh
./quickstart.sh -p risk --group monitor --case repeated-late-payments
./quickstart.sh -p agent-governance --group quota --case quota-exhausted
```

Quickstart reuses `target/example-tests/scenario.sqlite` and `quota.sqlite`.
The script locks these dedicated files, clears their tables and views before
and after each group, and starts and stops the loopback Mock for the group. A group selected with
`--group` automatically uses disposable Docker containers for external SQL
dependencies unless you specify `--configured`. Neo4j, Redis and ClickHouse groups need Docker in either mode. The CLI receives the prepared
resource configuration and evaluates requests. It does not install test data.

## Inputs and Outputs

Enter JSON values, including double quotes for strings. Edits stay in
memory. Each rerun restores the preceding requests in a fresh State store.
Try **Agent Governance → Tool calls per task** and change the third request's
`subject` to `"other"` to try a new task.

Each case shows the actual outcome alongside the expected outcome.
Details include returned fields, reasons and requested Actions when present.
The CLI uses a temporary home, the prepared SQLite files and local Service and Model responses.
It never delivers Actions. Source YAML and sample values retain their
original language.

## Test database configuration

For `[Docker]` and `[Neo4j]`, choose `d` to start Docker or `s` to skip. Batch runs share one
disposable graph and replace its data before each group. The fixture loader
never writes to a configured graph server. Redis and ClickHouse also use
disposable containers even with `--configured`. Both clients run inside
their containers. Try either group directly.

```sh
./quickstart.sh -p fraud --group device_score
./quickstart.sh -p fraud --group refund_velocity
```

For scenarios marked `[SQL]`, choose `d` for disposable Docker containers,
`c` for your own test servers or `s` to skip. The default is skip.
Local cases need no configuration. Actions are never dispatched.
Docker mode needs the Docker daemon. PostgreSQL and RisingWave cases
also need `psql` on the host. Docker runs the MySQL client in its container.

With `c`, only missing URLs for the selected scenarios are requested.
Input is hidden and lasts for the current selection. Use a test account
that can create and drop databases. Use a URL with a database name and
no query parameters. Percent-encode special characters in credentials.
Use disposable test servers only. The fixture clients do not support
custom TLS profiles or client certificates. If your server requires
them, use Docker instead. Keep production credentials out of the tour.

| Scenario | Binding | Client | URL format |
|---|---|---|---|
| Credit inquiry screening | `CORINT_SCENARIO_MYSQL_URL` | `mysql` | `mysql://user:password@host:3306/database` |
| Card authorization after declines | `CORINT_SCENARIO_POSTGRES_URL` | `psql` | `postgres://user:password@host:5432/database` |
| Payment in an unfamiliar city | `CORINT_SCENARIO_RISINGWAVE_URL` | `psql` | `postgres://user:password@host:4566/database` |

The runner connects to the supplied database to create a separate
`codel_test_…` database. It seeds only that new database and removes it
after the run, including on errors, Ctrl-C and SIGTERM. If cleanup fails,
inspect the reported database name. A forced kill or server outage can
prevent cleanup. When creation is unconfirmed, the runner reports the
name and leaves it for ownership verification. Never remove a database
solely because its name starts with `codel_test_`.

Before seeding, the runner checks the declared URLs and paths with
[`catalog check --plan`](../cli/README.md#check-sql-schemas-on-demand)
and checks each external asset against the pipelines that use it.

Use `./quickstart.sh --configured` to select this mode up front.
For `./quickstart.sh --all --configured`, set all three variables first.
Batch runs report missing names and exit without prompting.

## FAQ

**How do I run without prompts?** Use `./quickstart.sh --all` for 80 local
cases. It skips 24 Neo4j, 3 Redis and 11 external SQL cases before provisioning.
A baseline mismatch or execution error returns a nonzero exit code.

**How do I run database scenarios with Docker?** Start Docker and install `psql`.
Use `./quickstart.sh --docker` for the menu or `./quickstart.sh --all --docker`
for all 118 cases. Quickstart retains `--external` as an alias for `--docker`. The script creates disposable MySQL, PostgreSQL, RisingWave,
Neo4j, Redis and ClickHouse containers as needed and removes them on exit. It ignores
existing scenario database URLs.

**Can I reuse a build?** Pass `--cli ./target/debug/codel` for a CLI
built from the same checkout. Relative paths start in your original working
directory. A bare command name is looked up on `PATH`. For contributor checks, see the
[testing runbook](../runbooks/testing.md).

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-27 | Add the embedded Playground workflow and its simulator. |
| 2026-12-26 | Document Playground, session reuse, test data isolation, decision analysis and downloadable examples. |
| 2026-12-25 | Document the web simulator, Docker mode, Kafka delivery, policy navigation and offline replay. |
| 2026-12-22 | Select cases by stable ID. |
| 2026-12-20 | Document the tour, database configuration and automatic cleanup. |
