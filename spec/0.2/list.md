# Codel List membership

## Identity and binding

A source-backed `lists` collection contains one or more
[List definitions](schema/external.json#/definitions/list).
Each requires an `id` and at least one of `backend` or `datasource`.
The `file` backend also requires `path`. Use `import.lists` for cross-file
references. A host may bind a List directly without a source file.

### Source fields

| Field | Contract |
|---|---|
| `id` | Required nonblank List ID. Use identifier segments separated by dots. |
| `backend` | `memory`, `file`, `postgresql`, `sqlite`, `redis` or `api`. Required if `datasource` is absent. |
| `datasource` | Nonblank host binding. Required if `backend` is absent. |
| `description`, `initial_values` | Optional string and optional array of strings respectively |
| `path`, `format` | Nonblank path required for `file`. Optional `txt`, `csv` or `json` format. |
| `table`, `value_column`, `expiration_column`, `db_path` | Optional nonblank database settings |
| `redis_key`, `redis_url` | Optional nonblank Redis settings |
| `cache_ttl`, `reload_interval` | Optional unsigned 64-bit durations in seconds. See [refresh rules](#refresh-rules). |
| `match_type` | Optional `exact` (default), `prefix` or `regex` |

The [source schema](schema/external.json#/definitions/list) checks these
fields. The binding determines persistence and supported settings.
Reject unsupported settings before use. Never substitute a different
match type.

```yaml
lists:
  - id: blocked_emails
    backend: memory
    initial_values: ["blocked@example.test"]
  - id: trusted_users
    backend: file
    path: trusted.txt
    format: txt
  - id: fraud.emails
    datasource: flagged_addresses
```

The host must bind each referenced ID. A case-sensitive reference names
one collection. Each dot-separated segment must be an expression identifier.
For example, `list.fraud.emails` selects the registered ID `fraud.emails`.

## Evaluation

| Expression | Meaning after a successful lookup |
|---|---|
| `facts.email in list.blocked_emails` | True when the queried value is a member |
| `facts.user_id not in list.trusted_users` | Negation of the membership result |

Pass the evaluated left operand to the provider only when the expression
is reached. A [literal array](expression.md#types-and-errors) needs no lookup.
`list.<id>` exposes no contents or status. Policy logic determines the
effect of a match, including precedence between conflicting Lists.

Negate only a successful result. An explicitly registered empty List
returns false for supported values. A missing binding or unavailable List
raises `E_LIST_UNAVAILABLE` at lookup. Propagate other lookup failures,
including for negated membership. A failed lookup cannot establish a miss.

### Invalid forms

Reject `backend: file` without `path` and `initial_values: [42]`.
Use `facts.email in list.fraud.emails` to query the example collection.
Reject `list.fraud.emails.matched == true`. A List is a membership
operand and exposes no fields.

## Matching

A lookup succeeds with true when at least one stored entry matches.
For stored entry `"acct-"` and query `"acct-7"`, `exact` misses and `prefix` hits.

| `match_type` | Operation |
|---|---|
| `exact` | Compare the complete query key with a stored key. |
| `prefix` | Test whether the query string starts with the stored string. |
| `regex` | Treat each stored string as a pattern and search the query string using [Codel regex semantics and limits](expression.md#string-operators). |

Prefix and regex require strings. Reject invalid patterns when loading
entries. A pattern error cannot establish a miss. No implicit trimming,
case folding or Unicode normalization applies to the query.

For exact matching, the binding determines accepted types. The Memory
and File adapters use the following conversions.

| Query value | Memory | File |
|---|---|---|
| String | Exact, case-sensitive key | Exact, case-sensitive key |
| Number or Boolean | Converted to a string key | Converted to a string key |
| `null` | Uses the key `"null"` | Membership is always false |
| Array or object | Uses its serialized JSON text as the key | Lookup fails with an invalid-value error |

Thus `42` and `"42"` share a key. Serialized objects have no portable
structural equality guarantee. A null passed to a provider is distinct
from an absent input. File loading trims stored lines and ignores blank
and comment lines. Membership implies no domain extraction or CIDR matching.

### Refresh rules

Omitted settings inherit the binding's defaults. An explicit zero disables
the corresponding mechanism.

- `cache_ttl` bounds reuse of a successful hit or miss from lookup completion.
  Scope entries by host, List ID, matching mode, typed query and dataset
  revision. Never cache errors or reuse an answer after its entry expires.
- `reload_interval` sets the period between refreshes of a loaded List.
  Zero still allows the initial load. Publish a complete replacement
  atomically and invalidate prior cached answers. A failed refresh cannot
  install an empty List. The binding may retain a valid previous snapshot,
  otherwise the List is unavailable.
