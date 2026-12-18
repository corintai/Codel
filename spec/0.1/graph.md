# Codel Graph

A Graph counts distinct matching nodes reachable from a starting node
within a bounded number of hops.

Check the [external contract](contracts.md#list-graph-and-state) when a catalog is supplied.

## Declaration

Use a nonempty `graph` sequence. Each item requires a [resource ID](overall.md#document-and-resource-constraints)
unique within this kind. The required [`from`](overall.md#external-capabilities) selects an entry in `graphs`.
Optional fields are a nonblank `name` and a string `description`. For cross-file references use
[`import.graphs`](import.md#2-import-groups) in each referring file.

```yaml
graph:
  - id: authors
    from: authors
    start: facts.author_id
    relation: shares_device
    target: blocked_account
    hops: 2
```

The [Graph definition](schema/external.json#/definitions/graph)
also requires these fields.

| Field | Contract |
|---|---|
| `start` | Fact path to a string or integer node ID. |
| `relation` | Nonblank name of the edge relation to follow in its defined direction. |
| `target` | Nonblank name of the provider's predicate on destination nodes. |
| `hops` | Positive [exact integer](context.md#numeric-values). Reject unsupported depths. Never silently lower the bound. |

## Traversal and coverage

Use one provider snapshot. Follow the relation for one through `hops`
edges. Apply `target` to candidate nodes without pruning intermediate
nodes. Exclude the start even on cycles. Count each node ID once across
all paths and depths. In this example two paths to the same blocked
account contribute one.

Read `graph.<id>.complete` first. Only a complete traversal exposes
`graph.<id>.count`, a nonnegative exact integer. A complete empty result
has count zero. Truncation or incomplete coverage yields `complete: false`
with no count. A provider failure raises an error. See
[guard requirements](context.md#external-reads).

### Using a count

This decision fragment uses the Graph above and assumes a required
`facts.author_id`. A complete graph with fewer than two matches passes.
Incomplete coverage goes to review.

```yaml
decision:
  - when:
      all:
        - graph.authors.complete
        - graph.authors.count < 2
    results: {outcome: PASS}
  - default: true
    results: {outcome: REVIEW}
```

Reject `hops: 0`, `start: vars.author` and an unguarded
`graph.authors.count == 0`. Checking the count first can read an
unavailable value. Increasing `hops` can change both the count and
whether the provider can finish the traversal.
