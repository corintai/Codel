# Codel 0.1 rule index

Cite a rule by language version and ID, for example `0.1/R003`. IDs are
stable within this language version. The linked sections define each rule.
Examples assume all other requirements are satisfied.

| ID | Rule | Valid example | Counterexample | Diagnostic |
|---|---|---|---|---|
| `R001` | [Language version](overall.md#language-version) | Declare `codel: "0.1"` on the Registry. | Retry a Registry declaring `"0.2"` as 0.1. | `E_INVALID_VERSION` |
| `R002` | [Direct imports](import.md#4-resolution) | The file reading `feature.limit` imports its defining file through `import.features`. | Only the caller imports the definition. | `E_IMPORT_REQUIRED` |
| `R003` | [Expression scope](context.md#expression-scope) | Route on `facts.amount > 0` in the Registry. | Route on `feature.total > 0` there. | `E_INVALID_REF` |
| `R004` | [Event time](feature.md#event-time) | Use the timestamp inherited from the source binding. | Run an aggregate on an unbound time column inferred from a row. | `E_BINDING` |
| `R005` | [Nullable Features](feature.md#guarding-nullable-values) | Use `all: [feature.spent != null, 'feature.spent in [100, 200]']`. | Treat a positive row count as proof that a sum is non-null. | `W_NULLABLE_FEATURE` |
| `R006` | [Parallel reads](pipeline.md#25-parallel-reads) | Use two independent read-only Service operations. | Include a Service operation whose contract permits writes. | `E_BINDING` |
| `R007` | [State commit](state.md#commit-and-retries) | Commit staged writes together at one provider. | Submit one decision's writes to two providers. | `E_STATE_COMMIT` |
| `R008` | [Action parameters](action.md#decision-outputs) | Return `priority: 1` for a declared `INTEGER`. | Supply the string `priority: "1"` instead. | `E_TYPE` |

See [diagnostics](errors.md) for operation boundaries and
[import diagnostics](import.md#import-diagnostics) for resolution errors.
`R005` is advisory. Its warning never selects a decision or suppresses a
query error.
