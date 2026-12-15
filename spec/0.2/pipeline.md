# Codel Pipeline

A Pipeline routes calls and selects one decision. Define one `pipeline`
object per document. See the [Pipeline schema](schema/language.json#/definitions/pipeline).

| Field | Type and presence |
|---|---|
| `id`, `name` | Required [resource ID](overall.md#document-and-resource-constraints) and nonblank display name |
| `description` | Optional string |
| `when` | Optional entry condition, evaluated before steps or a direct decision |
| `entry` | Local step ID, required exactly when `steps` is present |
| `steps` | Optional nonempty sequence of `{step: ...}` objects |
| `decision` | Required ordered sequence ending in one default row |

## 1. Graph

Omit both `entry` and `steps` for a [decision-only Pipeline](../../examples/fraud/payment/pipelines/unhandled.yaml).
After a successful entry guard, evaluate its decision immediately with
empty local results and Service outputs. Reject `steps: []`.

Otherwise `entry` names a step with no predecessor. Each item of the nonempty `steps`
array wraps one `step` with a unique local `id`, nonblank `name` and `type`.
Every target names a local step or `end`. Follow explicit edges, independent
of YAML order. Reject missing targets, unreachable steps and cycles.
Reaching `end` evaluates `decision` exactly once.

## 2. Supported steps

| Step `type` | Required type-specific fields | Execution / local result |
|---|---|---|
| `rule` | `rule: <rule_id>`, explicit `next` | Returns status and, on completion, a Boolean match. |
| `ruleset` | `ruleset: <ruleset_id>`, explicit `next` | Returns status and, on completion, a local signal. |
| `pipeline` | `pipeline: <pipeline_id>`, explicit `next` | Returns status and the completed child's outcome as a signal. |
| [`service`](service.md#service-invocation-in-a-pipeline) | `service`, `operation`, explicit `next` | Stores mapped data at `service.<step_id>` or the explicit output path. |
| [`state`](state.md#writes) | `state` ID, `operation`, `value`, explicit `next` | Stage a typed write. Subsequent steps read the updated value through `state.<id>`. |
| `router` | Nonempty ordered `routes`, explicit `default` target | Selects one successor without creating a call result. |

Each [step type](schema/language.json#/definitions/step) accepts only its declared fields. Beyond the shared fields and the table above, only Service
accepts `params`, `timeout_ms` and `output`. All steps accept `when`. An omitted guard allows execution. See the
[Service](service.md#call-example) and [State](state.md#writes)
examples for their exact step forms.

### 2.1 Calls

Use only the selector for the declared type. Calls and State writes require `next`.
Guards, routes and decision conditions accept [expressions or groups](expression.md) in [Pipeline scope](context.md#expression-scope).

A State step may target the same State as an earlier step. It creates
no `results` entry. Parent and child calls share staged values and a
single [commit](state.md#commit-and-retries) through one State provider.

### 2.2 Routers

Only Routers define `routes` and `default`. A Router takes the first matching
`{when, next}` route, otherwise its default. It has no step-level `next`.

### 2.3 Call sites and graph limits

Within a Pipeline, each Rule, Ruleset or child Pipeline may have at most
one direct call site, even across mutually exclusive branches. Different
Pipelines may call the same resource.

The call graph allows at most 16 Pipeline levels, including the entry Pipeline,
and at most 4096 expanded nodes per root. Count one per Pipeline,
step, Ruleset and Rule invocation, expanding each call site separately.
Count each local step once even if multiple routes reach it. Count all
branches and all Rules in a veto. External declarations add no nodes. Recursive
calls are forbidden. All supplied Pipelines are checked, including unregistered
ones. Guards and routing do not remove nodes from these compile-time checks.
See [direct-call results](#32-direct-call-results) for call scoping.

### 2.4 Guard behavior

| Guard whose condition is false | Result and continuation |
|---|---|
| Registry-selected entry Pipeline's `when` | Returns `E_PIPELINE_SKIPPED`. Runs neither steps nor decision, and does not try another Registry entry. |
| Child Pipeline's own `when` | Returns `status: skipped` to its caller without running child steps or decision. The parent follows the call step's `next`. |
| Rule/Ruleset/Pipeline call step's `when` | Skips invoking the resource, records `status: skipped`, and follows the step's `next`. |
| Service step's `when` | Follow `next` without resolving parameters, calling the provider or writing an output. |
| State step's `when` | Follow `next` without evaluating `value` or staging a write. |
| Router step's `when` | Skips evaluation of all routes and follows the router's `default`. |

## 3. Results, decisions and actions

### 3.1 Combining signals

Pipelines never aggregate or expose scores. A [Ruleset](ruleset.md) signal
does not override the caller's decision or stop its steps. For a mandatory
check, require a completed `pass` on every approving path.

### 3.2 Direct-call results

Use the resource ID in `results.<resource_id>`. Each Pipeline invocation
owns its direct-call results. A call must be reached on every incoming path
before even its status can be read. A Router bypass creates no entry.

| Call status | Fields |
|---|---|
| Completed Rule | `status: completed`, `matched` |
| Completed Ruleset | `status: completed`, `signal` from the conclusion or veto |
| Completed child Pipeline | `status: completed`, `signal` from its selected outcome |
| Reached and skipped | `status: skipped` only |

Prove completion before reading a signal or match. For example, use
`results.risk.status == "completed" && results.risk.signal == "pass"`
when the call has a guard. Reject unknown statuses and signals outside
the called resource's declared outcomes. A parent cannot inspect child
internals or implicitly forward child reasons, response fields or actions.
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
| `reasons` | Optional nonempty ordered list. Each reason has a code matching `^[A-Z][A-Z0-9_]*$` and `public` or `internal` visibility. Reject duplicates and conflicting visibility. The first code is primary. Only public codes may leave the trusted boundary. |
| `set` | Optional nonempty map from plain [identifiers](expression.md#operator-precedence) to [scalar values](expression.md#value-expressions-and-interpolation). Never writes to `vars`. |
| `actions` | Optional ordered list of unique, nonblank strings. |

Evaluate the selected row’s values in ascending ASCII field order against one snapshot.
A whole `${...}` preserves its scalar type. Interpolated text returns a string.
Sibling fields cannot read each other. On failure, return no
partial values or intents.

The engine returns intents without executing them. The host handles final
intents. Only the selected row supplies reasons. Translation may change
display text only. Rule hits never add reasons automatically.

## 4. Routing and guarded calls

Assume a required Boolean `facts.manual`, a directly imported Ruleset
`screening` with `pass` and `decline` signals, and a child `inspect`
that can return `approve`. Manual requests bypass screening and skip the child.

```yaml
import:
  rulesets: [rulesets/screening.yaml]
  pipelines: [pipelines/inspect.yaml]
pipeline:
  id: intake
  name: "Screen incoming requests"
  entry: select_path
  steps:
    - step:
        id: select_path
        name: "Choose screening path"
        type: router
        routes:
          - when: facts.manual
            next: inspect_request
        default: screen
    - step:
        id: screen
        name: "Screen automatic requests"
        type: ruleset
        ruleset: screening
        next: inspect_request
    - step:
        id: inspect_request
        name: "Inspect only cleared requests"
        type: pipeline
        pipeline: inspect
        when: '!facts.manual && results.screening.signal == "pass"'
        next: end
  decision:
    - when: results.inspect.status == "completed" && results.inspect.signal == "approve"
      results: {outcome: approve}
    - default: true
      results: {outcome: review}
```

On the manual path `screen` is **bypassed**. There is no
`results.screening`. The left operand prevents its read because `facts.manual` is immutable. Every path
reaches `inspect_request`, so the decision can always read
`results.inspect.status`. A false guard **skips** the child.
Only a completed approval avoids review.

| Invalid edit | Correction |
|---|---|
| Read `results.screen.signal` | Use the Ruleset ID `screening`. |
| Read `results.screening.status` unconditionally at the join | Prove that the path reached `screen`, or route both paths through a guarded call. |
| Read `results.inspect.signal` before checking completion | Put the status check first in `&&`. |
| Add `next` to `select_path` | Keep each route's `next` and the Router's `default`. |
| Add `results.screening.score` to the decision | Put the threshold in the Ruleset conclusion. |

For direct Rule calls see the [minimal policy](overall.md#minimal-policy).
For a full multi-file example see [payment screening](../../examples/fraud/payment/pipelines/payment.yaml).
