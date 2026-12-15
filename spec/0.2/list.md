# Codel List membership

## Identity and binding

A source-backed `lists` collection contains one or more
[List definitions](schema/external.json#/definitions/list).
Declare every referenced List, including those populated entirely by
the host. Use `import.lists` for cross-file references. Each ID resolves
to one declaration before provider configuration.

### Source fields

| Field | Contract |
|---|---|
| `id` | Required identifier or dot-separated identifiers. Case-sensitive. |
| `datasource` | Required nonblank logical host binding. |
| `description` | Optional string. |
| `match_type` | `exact` (default), `prefix` or `regex`. |
| `cache_ttl`, `reload_interval` | Optional unsigned 64-bit durations in seconds. See [refresh rules](#refresh-rules). |

```yaml
lists:
  - id: blocked_emails
    datasource: blocked_addresses
  - id: trusted_users
    datasource: trusted_accounts
  - id: fraud.emails
    datasource: flagged_addresses
```

The host supplies storage, contents, file parsing, connection settings
and credentials. Reject unsupported matching or refresh behavior.
`list.fraud.emails` selects the complete ID `fraud.emails`.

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
returns false for supported values. A missing binding or unavailable declared List
raises `E_LIST_UNAVAILABLE` at lookup. Propagate other lookup failures,
including for negated membership. A failed lookup cannot establish a miss.

### Invalid forms

Reject a missing `datasource` or a reference with no visible declaration.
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

For exact matching, compare scalar keys using Codel equality for
compatible types. Bind the collection with one scalar key type. Never
serialize objects or coerce numbers to text. A null, collection or
incompatible query raises `E_TYPE`, including under negation. Check
a nullable operand before lookup. The host must preserve these rules
when moving a collection between backends.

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
