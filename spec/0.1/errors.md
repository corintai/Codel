# Codel diagnostics

Report the operation (`validate`, `resolve`, `compile` or `execute`),
a stable code and a message identifying the failed contract. Include the
source label and field path when available. Preserve the original location
through normalization. Include the import or call path where relevant.
Keep credentials and sensitive payloads out of diagnostics.

Use the most specific applicable code for each failure. Report failures
at the operation that detects them, even if one tool combines operations.
An unhandled failure stops evaluation. Never select a fallback decision,
publish partial results or release intents because of an error.

A source location identifies the original file in `source` and a
document-relative JSON Pointer in `field`. When available, `span` gives
the zero-based YAML `document` and a half-open range from `line`, `column`
to `end_line`, `end_column`. Lines count from the start of the file.
Lines and Unicode character columns start at one. An empty range marks
a known starting point when the end is uncertain.

## Authoring warnings

`W_NULLABLE_FEATURE` identifies a [potentially null Feature](feature.md#guarding-nullable-values)
at a use requiring a non-null value or a potentially null output.
Arithmetic can propagate null into a comparison without a guard.
Include the Feature ID, possible causes and a suggested guard.
A warning alone does not invalidate the policy. A successful query with
no value remains distinct from a failed query.

`W_REDUNDANT_GUARD` identifies a guard whose condition is already guaranteed
by earlier control flow or an enclosing guard.

## Source and compilation

| Code | Condition |
|---|---|
| `E_INVALID_VERSION` | Missing, non-string or unsupported `codel` on the Registry, or a `codel` declaration outside the Registry document. |
| `E_UNKNOWN_FIELD` | Unknown property in a closed declaration or condition group. |
| `E_INVALID_STRUCTURE` | Other malformed document or resource, including duplicate keys, missing required fields, illegal selectors or misplaced defaults. |
| `E_INVALID_EXPRESSION` | Malformed expression, invalid substitution or unknown escape. |
| `E_EXPRESSION_LIMIT` | Token, AST depth or literal array limit exceeded. |
| `E_INVALID_REGEX` | Invalid or over-limit pattern. |
| `E_INVALID_REF` | Unknown function, invalid namespace, field, scope or access without proof of availability. |
| `E_TYPE` | Wrong argument count or invalid operand, assignment or element type. Also applies to dynamic type failures during evaluation. |
| `E_INVALID_GRAPH` | Invalid control flow, recursive calls or exceeded static graph limits. |
| `E_IMPORT_LIMIT` | Source size, import depth/count, Feature group expansion or table expansion limit exceeded. |
| `E_BINDING` | Incompatible resource, parameter or Action signature when compiling against a resource catalog. |

Use the [import diagnostic table](import.md#import-diagnostics) for paths,
dependencies, duplicate resources and unresolved targets. Use `E_UNRESOLVED_REFERENCE` for missing or wrong-kind targets in
source and normalized policies. For example, an unknown Registry target
is a `resolve` failure at `/registry/0/pipeline` for the first row. An invalid
condition in that row is a `compile` failure at `/registry/0/when` or its
offending child.

## Execution

| Code | Condition |
|---|---|
| `E_INPUT_SCHEMA` | Request violates its declared schema, including invalid array elements. |
| `E_NO_PIPELINE_MATCH` | No Registry entry matched. |
| `E_PIPELINE_SKIPPED` | The selected entry Pipeline rejected the request at its guard. A skipped child returns a status. |
| `E_MISSING_INPUT` | An evaluated read requires an absent optional input. |
| `E_RESULT_UNAVAILABLE` | An evaluated read requires an unavailable call result, output or guarded observation field. |
| `E_DIVISION_BY_ZERO` | Ordinary division or remainder by zero. Feature formulas yield null. |
| `E_NUMBER_OVERFLOW` | Nonfinite numeric result or overflow of an exact integer operation, including State increments. |
| `E_SCORE_OVERFLOW` | A Ruleset addition exceeds signed 32-bit range. |
| `E_EXECUTION_LIMIT` | Host execution budget exhausted. Report the configured limit. |
| `E_LIST_UNAVAILABLE` | Missing List or unavailable List binding during lookup. |
| `E_BINDING` | Other missing, ambiguous or incompatible provider binding. |
| `E_AS_OF_UNAVAILABLE` | The binding cannot honor required historical visibility. |
| `E_PROVIDER` | Unhandled external operation failure or invalid provider response. |
| `E_TIMEOUT` | The provider exceeded its operation deadline. |
| `E_TRANSPORT` | Connection or transfer failed. |
| `E_STATE_CONFLICT` | State revision or absence changed before commit. No writes applied. |
| `E_STATE_COMMIT` | Other commit failure, multiple write providers or uncertain commit. Indicate whether the commit outcome is unknown. |

Every [Feature query failure](feature.md#query-failures) stops execution.
Only a successful Lookup or Temporal query can report an absent value as null. For [Service calls](service.md#failure-handling),
operation timeouts, transport failures and HTTP 5xx produce a null
output and `FAILED` status. A request deadline still aborts evaluation.

On failure discard uncommitted [State writes](state.md#commit-and-retries).
An uncertain commit requires host reconciliation. Earlier external effects
cannot be rolled back by the engine.
