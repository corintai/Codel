# Inspect and export resource contracts

[Resource configuration](resources.md#binding-contract) · [CLI](../cli/README.md#runtime-home-and-resource-catalog) · [Policy checks](../../spec/0.1/contracts.md)

## Resource Catalog

Each policy set has one resource configuration, `config/<id>/resources.yaml`.
The engine derives a read-only Catalog in memory when it loads resources.
It includes logical contracts such as Feature sources, Lists, Models, Services,
Graphs, State stores and Action destinations. Provider credentials, connection
URLs and physical routing stay in the configuration. Use environment references
for secrets and keep descriptions and logical names safe to share.

From a checkout, inspect current resources or export a public JSON snapshot
for a consumer without access to the YAML.

```sh
resources=examples/config/risk/resources.yaml
codel catalog describe --offline --resources "$resources" borrower_profiles
codel compile --offline -p examples/policies/risk --resources "$resources"
codel catalog export --offline --resources "$resources" --output risk-snapshot.json
```

Omit `--output` for stdout. A snapshot captures a revision for comparison,
sharing or SDK replay. Normal compilation, queries and tests write no Catalog.
The CLI accepts a YAML or JSON `ResourceConfig` file with `--resources`.
An exported `ResourceCatalog` contains public contracts and cannot be passed
to that option. Use `catalog diff` or `catalog impact` to compare snapshots.

In Rust, `ResourceConfig` holds the trusted configuration. Load a YAML or
JSON file with `ResourceConfig::from_file`, read bytes with `from_yaml`
or `from_json`, or pass a database JSON object to `from_value`. Calling
`config.catalog()` projects logical metadata without resolving secrets,
opening connections or scanning databases. Apply any host restrictions first.
After activation, `runtime.catalog()` projects the authorized assets.
The [v12 snapshot](../../packages/codel-runtime/schema/catalog.json) contains `schema_version: 12`,
a content hash in `revision` and one map per nonempty resource group.
A resource's group and map key identify it. Read the authorized signature
directly from the entry. For example, `describe("borrower_profiles")`
returns the body of `feature_sources.borrower_profiles`, including
`lookup.keys` and `fields`. Search also matches group names and permitted
capability names such as `feature.lookup`.

A Service operation contains `params`, `response` and the derived
`read_only` flag. Only State stores publish explicit `capabilities`,
either `[read]` or `[read, write]`. Provider-level capability allowlists
still restrict what the host may expose. See the
[matching rules](../../spec/0.1/contracts.md) for each resource kind.

### Migrate resource configuration and snapshots

Rename `bindings.yaml` to `resources.yaml` in each configuration directory
and runtime home. Keep relative paths intact. Update launch scripts and
any saved source override. Keep the matching configuration revision for
standalone records. Pass its path with `--resources FILE`. The CLI derives
contracts from that configuration. Public JSON exports are for inspection,
comparison and SDK consumers. Playground replay packages load their own
frozen contracts from `scenario.json`.

For v12 move `aggregate.timestamp` and `temporal.timestamp` to one
`feature_sources.<name>.timestamp` in `resources.yaml`. Choose the column that
represents [event time](../../spec/0.1/feature.md#event-time) for the source.
Remove time selectors from policies and re-export any shared snapshots. Keep
`available_at` for publication visibility. A missing event time binding
fails with `E_BINDING`, even if a column is named `event_timestamp`.
Refresh older snapshots of SQL event sources that use a binding-level
`available_at` so offline rows inherit the same publication field.
When an append-only event source has no default publication column,
the Catalog reports `requires_available_at: true`. Supply an INTEGER
column in the aggregate's `available_at`. Current SQL event sources
without a default report `requires_available_at: false`. They allow
omission and still require INTEGER seconds for an explicit column.
Refresh older snapshots to carry this check into offline binding.
This optional metadata changes the Catalog revision. Keep the original
snapshot for historical replay. See [publication visibility](../../spec/0.1/feature.md#time-windows).

For v11 replace the old list of supported modes with one `match_type` per
logical List. Publish two names if consumers need distinct modes.
A State store with one value type allows the policy to omit `value_type`.
Model inputs and outputs, Graph relation and target, and delivery parameters
belong to the corresponding Catalog entries. Use `Policy::with_catalog`
to run an offline fixture with resolved List modes and output types.

Rename the old provider keys `datasets` and `stores` to `feature_sources`
and `state_stores`. Rebuild exported snapshots from the migrated resource configuration.
Older snapshots and configurations are rejected.
See [describing Feature sources](#describing-feature-sources)
for the binding formats and visibility rules.

Avoid sensitive information
in descriptions. Provider IDs, SQL tables, secrets, transport addresses,
raw entries, graph data and physical subscribers stay private. One logical
destination appears once even when it has several subscribers.

`ResourceCatalog::from_json` checks the format and digest. The digest detects
changes to the projected contract. It cannot establish trust or freshness.
`Policy::check_catalog` checks all referenced assets against their signatures.
Activation still checks connector-specific rules such as SQL mappings and
HTTP paths. Live authorization applies to every call and delivery.

| SDK | Supply an in-memory object | Read the active catalog |
|---|---|---|
| Rust | `Runtime::from_resources(config, base)?` | `runtime.catalog()` |
| Python | `Policy(root, resources=document)` or `Engine(root, resources=document)` | `policy.catalog()` |
| TypeScript | `Policy.withResources(root, document)` or `Engine.withResources(root, document)` | `policy.catalog()` |
| Java | `Policy.withDocument(root, jsonObject)` or `Engine.withDocument(root, jsonObject)` | `policy.catalog()` |
| Go | `CompileWithDocument(root, doc)` or `OpenWithDocument(root, doc)` | `policy.Catalog()` |
| C ABI | Pass a JSON object as `resources` to `compile` or `open` | Request `catalog` with the handle |

Use trusted documents. The C ABI resolves relative paths in a supplied
object from the working directory captured when the handle opens. Prefer
absolute paths for external assets. A live handle retains that object across
policy reloads. To change the document, prepare a new handle or use a
[Rust host loader](../sdk/rust.md#database-backed-resource-configuration).
Resource Catalog access requires a managed runtime.

## Describing Feature sources

Use a feature source's `description` to explain what one record represents. For a
view, describe the result of the join or aggregation. A feature source description
takes precedence over the provider description. If both are absent, the
catalog omits the description.

Use double quotes around every `description` value in `resources.yaml`,
including provider, resource and column descriptions. This keeps text
such as `"Status: pending #1"` intact. Escape embedded double quotes
as `\"`. Existing unquoted YAML strings remain valid.

For SQL sources, put all queryable field names under `fields`. The long form requires
both `type` and a nonblank `description`. Include units, timestamps and
status meanings where they affect a decision. A short type such as
`account_id: STRING` is also valid and publishes only the type.

```yaml
feature_sources:
  fund_reservations:
    table: reservations
    timestamp: event_timestamp
    aggregate: {dimensions: [account_id], methods: [SUM]}
    description: "One hold on an account per row."
    fields:
      account_id: STRING
      amount_cents:
        type: INTEGER
        description: "Amount reserved in cents"
      status:
        type: STRING
        description: "A pending hold still counts against the account limit"
      event_timestamp:
        type: INTEGER
        description: "Time of the hold in UTC Unix seconds"
```

The provider binds one [event time](../../spec/0.1/feature.md#event-time)
per logical source. The Catalog publishes that choice with the source.
Other time columns can stay on the same table. Changing the selection
changes the Catalog revision without rewriting any policy.

Use the same logical types in the resource configuration and the catalog. Declare all columns the policy needs,
including lookup keys, grouping dimensions, filters and window timestamps.
For a JSON snapshot, describe the fields of each logical record. The
runtime reads these declarations without inspecting the database.

Only columns permitted by the SQL grants appear in the catalog. Columns
used for the host's row scope stay private. The same rules apply to their
descriptions. Treat every published description as public text and keep
credentials and private identifiers out of it. A change to a visible
description changes the catalog revision. See the [Risk example](../examples.md#domain-policies).

## Revision History

| Date | Changes |
| --- | --- |
| 2026-12-19 | Group Catalog migration and field descriptions. |
