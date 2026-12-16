# Codel Service

A Service defines named operations. The host supplies a connector and
credentials. Each logical name must resolve to one binding. Missing or
ambiguous bindings fail. No automatic discovery, retry or cache applies.

## HTTP definition

Put the definition under `service`. See the [payment Service](../../examples/fraud/payment/online/customer-risk.yaml)
and [HTTP schema](schema/external.json#/definitions/service).

| Field | Contract |
| --- | --- |
| `name` | Required Service identifier, referenced by Pipeline steps. |
| `timeout_ms` | Positive default timeout in milliseconds. Defaults to 10000. |
| `operations` | Required nonempty map keyed by operation identifier. |

Service names and operation keys are case-sensitive [identifiers](schema/common.json#/definitions/identifier).
Use `customer_risk` for a logical name. A hyphenated HTTP route belongs in `path`.

The host binds `name` to an HTTP or HTTPS base URL with a host, optional
path prefix and query, and no fragment. Credentials and authentication
headers belong to that binding. Reject an invalid binding with `E_BINDING`.

### Operation fields

| Field | Contract |
| --- | --- |
| `method` | Required HTTP method. Use `GET`, `POST`, `PUT`, `PATCH` or `DELETE`. |
| `path` | Required non-empty request path appended to the base URL's path prefix. `{name}` placeholders use resolved parameters. |
| `timeout_ms` | Optional positive timeout overriding the service default. |
| `params` | Optional [parameter defaults](#operation-defaults). Invocation parameters override these defaults. |
| `query_params` | Optional list of parameter names to include in the query string. |
| `request_body` | Optional string containing a JSON template with whole-value `${name}` placeholders. Allowed only for POST, PUT and PATCH. GET and DELETE reject it. |
| `response` | Optional object with optional `mapping` (identifier keys to nonblank response paths) and optional [`fallback`](#output-scope). |

## Service invocation in a Pipeline

For independent read-only GETs, a [parallel step](pipeline.md#25-parallel-reads)
uses the same request, timeout, mapping and fallback rules per member.

A [Service step](pipeline.md#2-supported-steps) requires `id`,
`service: <name>.<operation>` and `next`. Both identifiers are
case-sensitive. Resolve the first against the Service name and the second
against its `operations` map. Reject a bare name or a separate `operation`
field. A parallel member uses the same selector and inherits the group's
control flow.

Put `params` beside `service` on the step or individual parallel member.
Values override [operation defaults](#operation-defaults) by name.
The operation controls which parameters enter the URL path, query string
and JSON request body.

Optional fields on a standalone step are `name`, `params`, `when`, a positive `timeout_ms` and `output`.
Evaluate the guard in Pipeline scope before resolving parameters. A false
guard follows `next` without a call, output write or `results` entry.

### Output scope

A successful call replaces one whole output at `service.<step_id>` or
the specified `output`. Explicit targets are exactly `service.<name>` or
`vars.<name>` with one identifier. Never assign through a child path.
Read nested responses using dot paths such as `vars.stock.available`.

Each Pipeline invocation starts with empty `service` outputs. Only
[`vars`](context.md#request-variables) crosses calls. A bypass or skip
preserves earlier writes. Prove a write on every path to an ordinary
read. A [direct null comparison](expression.md#null-comparisons) on
a declared `vars` path also handles an absent output. Reuse
the same immutable guard when reading a conditional output. Reading
never invokes the operation. A missing output raises `E_RESULT_UNAVAILABLE`.

For a nonempty response mapping, reject references to unknown mapped
keys at compile time. After a conditional overwrite or branch join,
an unguarded read must be valid for every possible mapped response.
A matching immutable guard can establish which write ran.
A successful mapped object contains every key,
including keys mapped to null. An absent or null fallback disables recovery.

| `response.mapping` | Non-null fallback value (plain or explicit) |
|---|---|
| Omitted or empty | Any JSON value. Check raw field presence at runtime. |
| Nonempty | The Schema requires a nonempty object. The compiler requires exactly the mapping's output keys, regardless of order. |

For optional fields in a raw response, an ordinary missing read raises
`E_RESULT_UNAVAILABLE`. `exists` accepts only facts and variables. For a
parallel member named `lookup`, use the operation's mapping to read an
optional array element safely.

```yaml
response:
  mapping: {score: "items[0].score"}
```

Then `service.lookup.score != null` is false for an empty array, missing
score or explicit null, and true for a score of zero. If missing and null
must be distinguished, a standalone step can write the raw response to
`output: vars.lookup` and use `exists(vars.lookup.items[0].score)` before
comparing the value. Parallel members cannot specify `output`.

Check dynamic types at consumption. For `mapping: {risk: data.risk}`,
`fallback: {risk: 0}` is valid. Reject `0`, `{other: 0}` and `{risk: 0, extra: 1}`.

### Operation defaults

Operation defaults and step parameters share the [same form](schema/common.json#/definitions/params).
Use an identifier for each parameter name. Each value accepts a JSON
literal or a [value expression](expression.md#value-expressions-and-interpolation).
`customer_id: ${facts.id}` preserves the ID type. `note: "Order ${facts.id}"`
produces text and `note: "facts.id"` sends the literal path. A whole
expression may supply an array, object or null where the request mapping
accepts it. Literal arrays and objects pass through without evaluating
members. Reject parameter objects with a top-level `expr` key.

Expressions may use available `facts`, `vars`, `service` and `feature`
paths and literal array membership. The declaring file imports each
referenced Feature. Resolve all references and syntax even for overridden
defaults. Check the effective expressions for type and availability
at every use in the caller's Pipeline scope, under the step guard.
An unused default cannot require a particular caller's local output.
Reject unknown namespaces, forbidden references and intrinsically invalid
expressions such as `${1 + true}` even in overridden defaults.

Merge by name with step values taking precedence. Evaluate only the
winning parameters, once each in ascending ASCII name order. A missing
path or invalid type fails before sending. See the
[operation schema](schema/external.json#/definitions/operation).

## Call example

The following source defines a Service and a Pipeline in the same file.
Assume a required string `facts.item_id`. The binding supplies a Boolean
`stock.available`. In separate files add `import.services` to the Pipeline.

```yaml
service:
  name: catalog
  operations:
    stock:
      method: GET
      path: "/items/{item_id}"
      params: {warehouse: "central"}
      query_params: [warehouse]
      response:
        mapping: {available: stock.available}
        fallback: {available: false}
pipeline:
  id: check_stock
  name: "Check stock"
  steps:
    - id: lookup
      name: "Check availability"
      service: catalog.stock
      params:
        item_id: ${facts.item_id}
        warehouse: "east"
      next: end
  decision:
    - when: service.lookup.available != null && service.lookup.available
      results: {outcome: PASS}
    - default: true
      results: {outcome: HOLD}
```

For `facts.item_id` equal to `"A/42"`, this call requests
`GET /items/A%2F42?warehouse=east`. Omit `warehouse` at the call site to
use `central`. The response is available at `service.lookup`.

An unavailable item, a mapped null and the configured fallback all select
`HOLD`. Without the null guard, using null as a Boolean raises `E_TYPE`.
A timeout fails the call before any decision row is selected.

| Edit | Consequence |
|---|---|
| Set `output: vars.stock` | Read `vars.stock.available`. The default output path is no longer written. |
| Rename step `lookup` | Update incoming edges and reads of the default output. The Service name stays `catalog`. |
| Use `results.lookup.signal` | Invalid. A Service creates no direct-call result. |
| Add `when` to the step | Guard reads of the response on all paths where the step may skip. |
| Add a body to `stock` | Invalid for GET. |

## HTTP request mapping

Join the host base URL and `path` with one slash at the boundary. At compile time reject absolute
operation URLs, raw queries or fragments, backslashes, control characters
and `.` or `..` segments, including percent-encoded dots. At invocation substitute each
`{name}` once and percent-encode it as data. For example, `a/b` becomes
`a%2Fb`. Reject missing parameters, malformed or empty placeholders and
substitutions that would create dot segments.

Append `query_params` in order to the existing query. URL-encode names
and values and omit unresolved names. Paths and queries accept scalar
values and render null as an empty string. Reject arrays and objects.

In `request_body`, `name` refers only to a resolved parameter. Do not
parse policy expressions there. Both `${name}` and `"${name}"` insert a complete JSON
value with its type and escaping intact. Reject partial interpolation,
placeholders in keys, missing parameters, malformed placeholders and
invalid JSON before sending. Never rescan inserted data. To send literal
`${name}` text, put `label: "$${name}"` in `params` and insert the whole
`${label}` value in the body. The body itself has no `$$` escape.

## HTTP response mapping

Read the entire response before parsing JSON. Without a nonempty
`response.mapping`, return the parsed value unchanged. With a mapping,
require a JSON object or raise `E_PROVIDER`. Return only the mapped keys. Output keys are literal.
Paths traverse object fields separated by dots. Use zero-based unsigned
decimal indices such as `items[0].scores[1]` with no leading zeros (maximum
4294967295). A missing field, out-of-range index or wrong intermediate
container yields null for that key. Reject wildcards, expressions and
malformed indices at compilation. The top-level mapped body must be an object.

### Selective fallback

A plain non-null fallback covers `HTTP_ERROR` and `INVALID_RESPONSE`.
The key `on` in a fallback object selects the explicit form below. List
one or more distinct categories. Return `value` unchanged, without another
mapping pass. The same output key and type requirements apply to both forms.
When a mapped field is named `on`, write the explicit form, for example
`fallback: {on: [HTTP_ERROR, INVALID_RESPONSE], value: {on: false}}`.

```yaml
response:
  mapping:
    score: items[0].score
  fallback:
    on: [TIMEOUT, TRANSPORT_ERROR]
    value: {score: null}
```

| Category | Trigger |
|---|---|
| `TIMEOUT` | The host reports `E_TIMEOUT` for this operation. |
| `TRANSPORT_ERROR` | The host reports `E_TRANSPORT` for a connection failure or interrupted transfer. |
| `HTTP_ERROR` | A final HTTP status is outside 200–299. |
| `INVALID_RESPONSE` | A successful response has no decoded body or a mapped body is not an object. |

Propagate unselected errors. Invalid requests, missing bindings, malformed
provider envelopes, global budget failures and unknown State commit outcomes
cannot use Service fallback. A mapped null is a successful read. Make the
decision for unavailable data explicit. A timeout may leave a remote effect
unconfirmed. Recovery neither retries the operation nor proves it had no effect.

Timeouts are positive unsigned 64-bit millisecond values. Precedence is
step, operation, then Service (default 10000 ms).
Custom adapters use the step timeout or 10000 ms. A timeout stops waiting
and cannot undo remote side effects.
