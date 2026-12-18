# Codel Graph

A Graph counts distinct matching nodes reachable from a starting node
within a bounded number of hops.

Check the [external contract](contracts.md#list-graph-and-state) when a catalog is supplied.

## Declaration

Use a [Pipeline step](pipeline.md#2-supported-steps) or
[parallel member](schema/language.json#/definitions/graphCall).
Resolve `graph` in the Catalog group `graphs`. The Catalog supplies
`relation` and `target`. Reject either field on a step, a standalone
Graph declaration or a Graph import.

```yaml
- id: authors
  graph: author_network
  start: facts.author_id
  hops: 2
  next: end
```

`start` is a bare fact path to a string or integer node ID of the
published type. `hops` is a positive [exact integer](context.md#numeric-values)
at most `max_hops`. Reject excess depth without lowering it.
Each reached, enabled call performs one traversal. Use
[call statuses](service.md#output-scope) to handle failures and skips.
A completed call may still return incomplete coverage.

## Traversal and coverage

Use one provider snapshot. Follow the relation for one through `hops`
edges. Apply `target` to candidate nodes without pruning intermediate
nodes. Exclude the start even on cycles. Count each node ID once across
all paths and depths. In this example two paths to the same blocked
account contribute one.

After success read `graph.<id>.complete` first. Only a complete traversal exposes
`graph.<id>.count`, a nonnegative exact integer. A complete empty result
has count zero. Truncation or incomplete coverage yields `complete: false`
with no count. Malformed responses abort evaluation. See
[guard requirements](context.md#external-reads).

### Using a count

This decision fragment uses the Graph above and assumes a required
`facts.author_id`. A complete graph with fewer than two matches passes.
Incomplete coverage goes to review.

```yaml
decision:
  - when:
      all:
        - results.authors.status == "COMPLETED"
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
