# Codel Service

A Service defines named operations. The host supplies a connector and
credentials. Each logical name must resolve to one binding. Missing or
ambiguous bindings fail. No automatic discovery, retry or cache applies.

## HTTP definition

Put the definition under `service`. See the [payment Service](../../examples/fraud/payment/online/customer-risk.yaml)
and [HTTP schema](schema/external.json#/definitions/service).

| Field | Contract |
| --- | --- |
| `name` | Required non-empty logical service name, referenced by Pipeline steps. |
| `base_url` | Required HTTP or HTTPS URL with a host. An optional path prefix and existing query parameters are preserved. Fragments are rejected. |
| `auth` | Optional object with `type: header`, nonblank `name` and string `value`. |
| `timeout_ms` | Positive default timeout in milliseconds. Defaults to 10000. |
| `operations` | Required non-empty map of named operations. |

### Operation fields

| Field | Contract |
| --- | --- |
| `method` | Required HTTP method, case-insensitive, GET, POST, PUT, PATCH or DELETE. |
| `path` | Required non-empty request path appended to the base URL's path prefix. `{name}` placeholders use resolved parameters. |
| `timeout_ms` | Optional positive timeout overriding the service default. |
| `params` | Optional defaults from explicit context paths or scalar/null literals. Invocation parameters override these defaults. |
| `query_params` | Optional list of parameter names to include in the query string. |
| `request_body` | Optional string containing a JSON template with whole-value `${name}` placeholders. Allowed only for POST, PUT and PATCH. GET and DELETE reject it. |
| `response` | Optional object with optional `mapping` (output keys to nonblank response paths) and optional `fallback` (any JSON value). |

## Service invocation in a Pipeline

A [Service step](pipeline.md#2-supported-steps) requires `id`, `name`,
`type: service`, `service`, `operation` and `next`. The two names select
the binding and operation. Optional fields are `params`, a positive
`timeout_ms` and `output`. For conditional calls, use a Router. A Service
step rejects `when`.

### Output scope

Store a successful result at `service.<step_id>` by default. Explicit
`output` paths start with `service.` or `vars.` followed by one or more
dot-separated identifiers and overwrite the named path.
Each Pipeline invocation owns a fresh `service` namespace. If parent
and child each use a step named `lookup`, the parent still reads its own
`service.lookup` after the child returns. This also applies to explicit
`service.*` paths. Only `vars.*` outputs cross the call boundary.

Require a successful write on every path to a read. A Router bypass
leaves any prior value intact. An unavailable output raises
`E_RESULT_UNAVAILABLE`. Reading a result never calls the operation again. Check mapped values
before using them as scalar operands. Mappings declare no output type.
Check known binding types at compilation and dynamic types at the consuming
operation. A mapping key used in a dot path must be a single identifier.
See the [operation schema](schema/external.json#/definitions/operation).

### Operation defaults

Evaluate step parameters in lexical name order. Names must be nonblank.
Step values override operation defaults before resolving the remaining
defaults. Never evaluate an overridden default.

| Value | HTTP operation default | Pipeline invocation parameter |
|---|---|---|
| String, number, boolean or null literal | Supported | Supported |
| Direct array or object literal | Rejected by the definition schema | Supported |
| String beginning with `facts.`, `service.`, `vars.` or `feature.` | Reads that exact dot-separated context path | Parsed as an expression |
| Complete `${expression}` string | Kept as literal text | Evaluates the expression |

Use declared facts for request context, for example `note: facts.review_note`.
Invocation expressions use the four namespaces in the table. Literal
array membership is also available. Reject unknown references inside
`${...}`. Other strings are literal. Leave values inside literal arrays and objects
untouched. A missing default path or traversal through a non-object fails
the call. A present null is valid. A reference may yield an object or array
where the request mapping allows it.

## Call example

The following source defines a Service and a Pipeline in the same file.
Assume a required string `facts.item_id`. The binding supplies a Boolean
`stock.available`. In separate files add `import.services` to the Pipeline.

```yaml
service:
  name: catalog
  base_url: https://catalog.example.invalid
  operations:
    stock:
      method: GET
      path: /items/{item_id}
      response:
        mapping: {available: stock.available}
        fallback: {available: false}
pipeline:
  id: check_stock
  name: Check stock
  entry: lookup
  steps:
    - step:
        id: lookup
        name: Check availability
        type: service
        service: catalog
        operation: stock
        params: {item_id: facts.item_id}
        next: end
  decision:
    - when: service.lookup.available
      results: {outcome: pass}
    - default: true
      results: {outcome: hold}
```

An unavailable item and the configured fallback both select `hold`.
A successful object missing `stock.available` maps to null. Its use as
a Boolean fails with [`E_TYPE`](expression.md#missing-and-dynamic-values).
A timeout fails the call. Neither failure selects the default row.
To hold on a mapped null as well, guard the Boolean read with
`service.lookup.available != null && service.lookup.available`. This
guard has no effect on timeouts.

| Edit | Consequence |
|---|---|
| Set `output: vars.stock` | Read `vars.stock.available`. The default output path is no longer written. |
| Rename step `lookup` | Update `entry`, incoming edges and reads of the default output. The Service name stays `catalog`. |
| Use `results.lookup.signal` | Invalid. A Service creates no direct-call result. |
| Add `when` to the step | Invalid. Use a Router and read the response only on paths that ran the call. |
| Add a body to `stock` | Invalid for GET. |

## HTTP request mapping

Join `base_url` and `path` with one slash at the boundary. Reject absolute
operation URLs, raw queries or fragments, backslashes, control characters
and `.` or `..` segments, including percent-encoded dots. Substitute each
`{name}` once and percent-encode it as data. For example, `a/b` becomes
`a%2Fb`. Reject missing parameters, malformed or empty placeholders and
substitutions that would create dot segments.

Append `query_params` in order to the existing query. URL-encode names
and values and omit unresolved names. Paths and queries accept scalar
values and render null as an empty string. Reject arrays and objects.

In `request_body`, both `${name}` and `"${name}"` insert a complete JSON
value with its type and escaping intact. Reject partial interpolation,
placeholders in keys, missing parameters, malformed placeholders and
invalid JSON before sending. Never rescan inserted data.

## HTTP response mapping

Read the entire response before parsing JSON. Without a nonempty
`response.mapping`, or for a non-object response, return the parsed value
unchanged. Otherwise return only the mapped keys. Output keys are literal.
Source paths traverse dot-separated object fields. Array indexes and JSONPath
are unsupported. A missing field or non-object intermediate yields null for
that key without triggering fallback.

| Condition | Result |
|---|---|
| Final non-2xx status or invalid JSON after a complete read | Return a non-null `response.fallback` unchanged, bypassing mapping. Otherwise fail. |
| Invalid parameters, request construction error, connection failure, truncated body, timeout or other adapter failure | Fail without fallback. |

Timeouts are positive unsigned 64-bit millisecond values. Precedence is
step, operation, then Service (default 10000 ms).
Custom adapters use the step timeout or 10000 ms. A timeout stops waiting
and cannot undo remote side effects.
