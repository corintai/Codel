# Codel Pipeline

A Pipeline routes calls and selects one decision. Define one `pipeline`
object per document. See the [Pipeline schema](schema/language.json#/definitions/pipeline).

| Field | Type and presence |
|---|---|
| `id` | Required [resource ID](overall.md#document-and-resource-constraints) |
| `name` | Optional nonblank display name |
| `description` | Optional string |
| `when` | Optional entry condition, evaluated before steps or a direct decision |
| `step` | Optional nonempty sequence of step objects |
| `decision` | Required ordered sequence ending in one default row |

## 1. Graph

Omit `step` for a decision-only Pipeline.
After a successful entry guard, evaluate its decision immediately with
empty local results and call outputs. Reject `step: []`.

```yaml
pipeline:
  id: unhandled_event
  decision:
    - default: true
      results: {outcome: PASS}
```

With steps, execution starts at the unique step with no incoming edges.
Reject an explicit `entry`. Reject graphs with zero or multiple starting steps.
Count all edges, including guarded calls and default routes, regardless
of conditions. Each item in `step` is
a mapping with a unique local `id` and exactly one selector from the table
below. The selector determines the operation. A display `name` is optional
and must be nonblank when present. Reject a nested `- step:` wrapper around an item, a `type` field,
missing selectors and multiple selectors.

Each `next` targets a local step ID or the reserved
lowercase target `end`. Reaching `end` evaluates `decision` exactly once.
`END` has no special meaning. Follow explicit edges independent of YAML
order. Reject missing targets, unreachable steps and cycles.

## 2. Supported steps

| Selector | Other required fields | Execution / local result |
|---|---|---|
| `rule: <rule_id>` | `next` | Returns status and, on completion, a Boolean match. |
| `ruleset: <ruleset_id>` | `next` | Returns status and, on completion, a local signal. |
| [`table: <table_id>`](table.md) | `next` | Applies the first matching row and returns status and a local signal. |
| [`parallel`](#25-parallel-reads) | `next` | Groups independent reads. Each member writes `<kind>.<member_id>`. |
| `pipeline: <pipeline_id>` | `next` | Returns status and the completed child's outcome as a signal. |
| [`model: <asset>`](model.md) | `params`, `next` | Writes `model.<step_id>`. |
| [`graph: <asset>`](graph.md) | `start`, `hops`, `next` | Writes `graph.<step_id>`. |
| [`service: <service_id>.<operation_id>`](service.md#service-invocation-in-a-pipeline) | `next` | Checks [Catalog response fields](service.md#typed-response-fields) and stores data at `service.<step_id>` or the explicit output path. |
| [`state: <state_id>`](state.md#writes) | `operation`, `value`, `next` | Stage a typed write. Subsequent steps read the updated value through `state.<id>`. |
| `route` (ordered list ending in one default row) | None | Selects one successor without creating a call result. |

Each [step](schema/language.json#/definitions/step) accepts only its declared fields. Service and Model calls accept `params`. Only standalone Service steps accept `output`. All steps accept `when`. An omitted guard allows execution. See the
[Service](service.md#call-example) and [State](state.md#writes)
examples for their exact step forms.

### 2.1 Calls

Guards, routes and decision conditions accept [expressions or groups](expression.md) in [Pipeline scope](context.md#expression-scope).

A State step may target the same State as an earlier step. It creates
no `results` entry. Parent and child calls share staged values and a
single [commit](state.md#commit-and-retries) through one State provider.

### 2.2 Routers

A Router has a nonempty `route` list. Each row has `next` and exactly
one selector, `when` or `default: true`. Require exactly one default in
the final position, as in `decision` and `conclusion`. Select the first
matching row. If the Router's own guard fails, go directly to the last
row's `next` without evaluating route conditions. Reject step-level
`next` or `default` on a Router.

### 2.3 Call sites and graph limits

Multiple steps may call the same Rule, Ruleset, Table or child Pipeline.
Each reached call runs independently under its own guard and writes a
separate result keyed by its step ID. Calls still share request variables
and staged State. Each call site contributes to the expansion limits.

The call graph allows at most 16 Pipeline levels, including the entry Pipeline,
and at most 4096 expanded nodes per root. Count one per Pipeline,
step, Ruleset and Rule invocation, expanding each call site separately.
Add one per parallel member and one per row of each invoked Table,
including its separate `default`.
Count each local step once even if multiple routes reach it. Count all
branches and all Rules in a veto. External declarations add no nodes. Recursive
calls are forbidden. All supplied Pipelines are checked, including unregistered
ones. Guards and routing do not remove nodes from these compile-time checks.
See [direct-call results](#32-direct-call-results) for call scoping.

### 2.4 Guard behavior

| Guard whose condition is false | Result and continuation |
|---|---|
| Registry-selected entry Pipeline's `when` | Returns `E_PIPELINE_SKIPPED`. Runs neither steps nor decision, and does not try another Registry entry. |
| Child Pipeline's own `when` | Returns `status: SKIPPED` to its caller without running child steps or decision. The parent follows the call step's `next`. |
| Rule/Ruleset/Table/Pipeline call step's `when` | Skips invoking the resource, records `status: SKIPPED`, and follows the step's `next`. |
| Service, Model, Graph or parallel step's `when` | Follow `next` without resolving parameters, calling the provider or writing an output. |
| State step's `when` | Follow `next` without evaluating `value` or staging a write. |
| Router step's `when` | Skips evaluation of all routes and follows the default row's `next`. |

### 2.5 Parallel reads

```yaml
step:
  - id: collect
    parallel:
      - id: bureau
        service: signals.credit
        params: {amount: "${facts.amount}"}
      - id: payroll
        service: signals.income
        params: {months: 6}
    next: price
  - {id: price, table: limits, next: end}
```

Select 2–8 independent reads. Mix read-only [Service](service.md)
operations, [Models](model.md) and [Graphs](graph.md). Each member
supplies a unique local `id`, one selector and its inputs. Omit `next`,
`when`, `name` and `output` on members. Members cannot be edge targets.
Reserve their output paths. Keep the [Graph coverage guard](graph.md#traversal-and-coverage)
even if the group completed.

1. Evaluate the group guard once. A skipped group produces no outputs.
2. Prepare requests in declaration order using only data available before
   the group. Evaluate parameter dependencies normally. If preparation or
   the provider budget check fails, dispatch none of the group's reads.
3. The host may overlap the reads. Wait for the group before following
   `next`. Record replies in declaration order and apply each operation's
   [failure handling](service.md#failure-handling) in that order. The first unhandled error in that
   order aborts execution, independent of completion order.
4. Expose the member outputs together, including null for each failed
   member. Publish [member and group statuses](service.md#output-scope).
   Put dependent work in a subsequent step.

## 3. Results, decisions and actions

### 3.1 Combining signals

Pipelines never aggregate or expose scores. A [Ruleset](ruleset.md) signal
does not override the caller's decision or stop its steps. A `VETO`
Ruleset returns `PASS` or `DECLINE`. Only the entry Pipeline selects the
final outcome.

### 3.2 Direct-call results

Read `results.<step_id>`. For `{id: check, ruleset: risk, next: end}`,
use `results.check.signal`. The selector `risk` identifies the definition.
A second step calling `risk` has its own result. Each Pipeline invocation
owns its direct-call results. A call must be reached on every path
that evaluates its status. A Router bypass creates no entry.

| Call status | Fields |
|---|---|
| Completed Rule | `status: COMPLETED`, `matched` |
| Completed Ruleset | `status: COMPLETED`, `signal` from the conclusion or veto |
| Completed [Table](table.md) | `status: COMPLETED`, `signal` from the selected row |
| Completed child Pipeline | `status: COMPLETED`, `signal` from its selected outcome |
| Service, Model or Graph step, parallel member or group | `status: COMPLETED` or `status: FAILED` only when executed |
| Reached and skipped | `status: SKIPPED` only |

Prove completion before reading a signal or match. For example, use
`all: [results.risk.status == "COMPLETED", results.risk.signal == "PASS"]`
when the call has a guard. For `==`, `!=` and literal array membership, reject
unknown statuses and signals outside the called resource's possible outcomes.
String operators such as `contains` and `regex` take substrings or patterns. A parent cannot inspect child
internals or implicitly forward child reasons or response fields. Reject a call
to a Pipeline that declares nonempty `actions`.
Calls share [request variables](context.md#request-variables). Each Pipeline
invocation has a separate [Service output scope](service.md#output-scope).

Reject an unproven read at compile time with `E_INVALID_REF`. If a required
call result is unavailable during execution, raise `E_RESULT_UNAVAILABLE`.
A [null comparison](expression.md#null-comparisons) cannot bypass these checks.

### 3.3 Decision rows and action intents

Each row contains exactly one selector (`when` or `default: true`)
and a `results` object. The first matching row wins. Exactly one final default
is required. A decision may contain only the default.
See the [credit decision fragment](overall.md#decision-results).

| Field in `results` | Contract |
|---|---|
| `outcome` | Required. One of the [five outcomes](overall.md#signals-and-outcomes). |
| `reasons` | Optional nonempty ordered list. Each reason has a code matching `^[A-Z][A-Z0-9_]*$` and `PUBLIC` or `INTERNAL` visibility. Reject duplicate codes within a row. Each code must have a single visibility across all decision rows in the resolved policy, including unreachable rows and child Pipelines. Conflicts raise `E_INVALID_STRUCTURE`. The first code is primary. Only public codes may leave the trusted boundary. |
| `set` | Optional nonempty map from plain [identifiers](expression.md#operator-precedence) to [scalar values](expression.md#value-expressions-and-interpolation). Never writes to `vars`. |
| `actions` | Optional ordered list of [typed intents](action.md). Each Action ID occurs at most once per row. |

Evaluate the selected row’s values in ascending ASCII field order against one snapshot.
A whole `${...}` preserves its scalar type. Interpolated text returns a string.
Sibling fields cannot read each other. On failure, return no
partial values or intents.

The engine returns intents without executing them. The host handles final
intents. Only the selected row supplies reasons. Translation may change
display text only. Rule hits never add reasons automatically.

## 4. Routing and guarded calls

Assume a required Boolean `facts.manual`. The same file declares a Ruleset
`screening` with `PASS` and `DECLINE` signals and a child Pipeline `inspect`
that can return `APPROVE`. Manual requests bypass screening and skip the child.

```yaml
pipeline:
  id: intake
  name: "Screen incoming requests"
  step:
    - id: select_path
      name: "Choose screening path"
      route:
        - when: facts.manual
          next: inspect_request
        - default: true
          next: screen
    - id: screen
      name: "Screen automatic requests"
      ruleset: screening
      next: inspect_request
    - id: inspect_request
      name: "Inspect only cleared requests"
      pipeline: inspect
      when:
        all:
          - not:
              - facts.manual
          - results.screen.signal == "PASS"
      next: end
  decision:
    - when:
        all:
          - results.inspect_request.status == "COMPLETED"
          - results.inspect_request.signal == "APPROVE"
      results: {outcome: APPROVE}
    - default: true
      results: {outcome: REVIEW}
```

On the manual path `screen` is **bypassed**. There is no
`results.screen`. The first condition prevents its read because `facts.manual` is immutable. Every path
reaches `inspect_request`, so the decision can always read
`results.inspect_request.status`. A false guard **skips** the child.
Only a completed approval avoids review.

| Invalid edit | Correction |
|---|---|
| Read `results.screening.signal` | Use the step ID `screen`. |
| Read `results.screen.status` unconditionally at the join | Prove that the path reached `screen`, or route both paths through a guarded call. |
| Read `results.inspect_request.signal` before checking completion | Put the status check first in `all`. |
| Add `next` to `select_path` | Put `next` on every route, including the final default. |
| Add `results.screen.score` to the decision | Put the threshold in the Ruleset conclusion. |

For direct Rule calls see the [minimal policy](overall.md#minimal-policy).
For a Pipeline that imports a Rule and a Feature see [import resolution](import.md#4-resolution).
