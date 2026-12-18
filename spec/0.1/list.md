# Codel List membership

Check the [external contract](contracts.md#list-graph-and-state) when a catalog is supplied.

## Identity and binding

Reference `list.<asset>` directly on the right of a membership test.
Resolve everything after `list.` as one case-sensitive Catalog key,
including dots. For example, `facts.email in list.fraud.emails` selects
`fraud.emails` in `lists`. The Catalog supplies `key.type` and one
`match_type`. The policy cannot override the mode or alias the asset.
Reject a List declaration or List import.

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

Reject an unknown asset when checking the Catalog.
Reject `list.fraud.emails.matched == true`. A List is a membership
operand and exposes no fields.

## Matching

A lookup succeeds with true when at least one stored entry matches.
For stored entry `"acct-"` and query `"acct-7"`, `EXACT` misses and `PREFIX` hits.

| `match_type` | Operation |
|---|---|
| `EXACT` | Compare the complete query key with a stored key. |
| `PREFIX` | Test whether the query string starts with the stored string. |
| `REGEX` | Treat each stored string as a pattern and search the query string using [Codel regex semantics and limits](expression.md#string-operators). |

Prefix and regex require strings. Reject invalid patterns when loading
entries. A pattern error cannot establish a miss. No implicit trimming,
case folding or Unicode normalization applies to the query.

For exact matching, compare scalar keys using Codel equality for
compatible types. Bind the collection with one scalar key type. Never
serialize objects or coerce numbers to text. A null, collection or
incompatible query raises `E_TYPE`, including under negation. Check
a nullable operand before lookup.

### Refresh rules

The host controls caching and refresh. A failed refresh never establishes
that a key is absent. The host may retain a valid snapshot or report that
the List is unavailable. A refresh must publish a complete snapshot.
