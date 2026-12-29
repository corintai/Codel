# Codel expressions

[Scope](context.md#expression-scope) determines which references are valid.
A [condition](schema/common.json#/definitions/condition) returns a Boolean.
[Values](schema/common.json#/definitions/value) can be literals, typed
expressions or interpolated strings.

## Choosing the value form

| Position | Form | Example |
|---|---|---|
| Registry, Rule, Pipeline, step, route, conclusion or decision `when` | Bare Boolean expression or condition group | `when: facts.enabled` |
| [Table](table.md) input cell | Wildcard or comparison with a scalar literal | `">= 750"` |
| Rule `set`, Table variable output, decision `results.set`, State `value` | Scalar literal, expression or text | `vars.limit: ${facts.income * 3}` |
| Service step `params` | JSON literal, expression or text | `customer_id: ${facts.customer.id}` |
| Feature query | [Row predicates](feature.md#row-filters-and-templates) with bare fact paths | `where: id == facts.id` |
| Feature formula or row predicate | [Feature grammar](feature.md#expression) | `where: status in facts.statuses` |
| State key, Graph start | Bare fact path | `key: facts.id` |
| [Model parameters](model.md#input-dependencies) | Scalar literal or value expression | `frequency: "${feature.count}"` |

### Value expressions and interpolation

Apply the following rules to decoded YAML strings in value positions
only. Keys, IDs, condition strings and paths have their own syntax.
Never evaluate request data or provider responses as source.

```yaml
set:
  vars.label: "facts.amount"
  vars.amount: ${facts.amount}
  vars.total: "${facts.amount + 1}"
  vars.large: ${facts.amount >= 100}
  vars.message: "Order ${facts.id} costs ${facts.amount}"
  vars.example: "$${facts.amount}"
  vars.summary: |-
    Order ${facts.id}
    Amount: ${facts.amount}
```

- A single `${expression}` spanning the entire string preserves the
  result type. YAML quotes have no effect on this rule. For integer
  `facts.amount` equal to 100, `vars.amount` is the integer 100,
  `vars.total` is the integer 101 and `vars.large` is Boolean true.
- Surrounding text, including spaces, or multiple substitutions produce
  a string. Evaluate substitutions left to right. Preserve strings,
  render Booleans as `true` or `false`, integers in base ten and numbers
  using the decimal rules below. Null, arrays and
  objects in text raise `E_TYPE`. A whole expression may return them
  only where the destination permits them.
- Plain text stays literal. `vars.label` holds the text `facts.amount`.
  Write `$${` to emit a literal `${`. Thus `vars.example` holds the text
  `${facts.amount}`. Never scan inserted values again.

For NUMBER, choose the shortest significant decimal digits that round
back to the same binary64 value using nearest, ties to even. Among equally
short choices use the closest, then the even last digit. Render both zeros
as `0.0`. For a nonzero magnitude with normalized decimal exponent from
−5 through 15 use fixed notation and append `.0` to whole numbers.
Otherwise use one digit before the optional decimal point, lowercase
`e`, a mandatory exponent sign and no leading exponent zeros.
Prefix negative values with `-`. Examples in order are
`1.0`, `0.00001`, `1e-6`, `1000000000000000.0` and `1e+16`.
These rules apply to text interpolation, independently of JSON transport.

[YAML decoding](overall.md#writing-strings) applies indentation, folding
and trailing line breaks before substitution. `vars.summary` contains one line break between
its two lines and none at the end. Only a decoded value consisting entirely
of one substitution preserves the expression's type.

Scan left to right. Outside expressions recognize `$${` before `${`.
An expression ends at the first `}` outside an expression string.
Respect [string escapes](#operator-precedence) inside the expression.
Reject empty, unterminated or nested expressions with
`E_INVALID_EXPRESSION`. Parse and check every substitution in the
enclosing scope, even in skipped branches. Apply the destination type
check to the result. Stop at the first evaluation error.

Use `set: {vars.amount: "${facts.amount}"}` in a YAML flow mapping.
Quote the entire value in flow collections or when YAML punctuation
would split a plain scalar. In a block mapping `vars.amount: ${facts.amount}`
is sufficient. A Boolean literal `true` and `"${true}"` both produce a
Boolean in a value field. `"true"` is a string.

Keep conditions bare. Use `when: {not: [facts.disabled]}` for a negated
condition and `when: "true"` for a constant condition.
[Service parameters](service.md#parameters) use the same value rules.

## Array indices

In expressions, index an array after a named field of `facts`, `vars` or
`service`. Use an unsigned decimal integer literal from 0 to 4294967295,
without leading zeros. Reject negative indices, computed indices and wildcards.
Facts have scalar array elements. Dynamic Service data can contain nested
arrays and objects, such as `service.lookup.items[0].score`. For optional
Service fields see [output scope](service.md#output-scope).
`exists(service.lookup.items[0])` is invalid.

Prove each fact element with `exists(facts.scores[0])` before an ordinary
read, even for a required array. The test also proves the parent path.
Another index or a test of the array alone gives no such proof.
Reject an unguarded read with `E_INVALID_REF`. For a Service response
stored in `vars.lookup`, test `vars.lookup.items[0] != null`.
Both tests are false out of range. Missing dynamic output elements raise
`E_RESULT_UNAVAILABLE` on ordinary reads. Indexing a non-array raises
`E_TYPE`. Table inputs, State keys, Graph starts and Lookup keys use
dotted paths without indices. See [Feature predicates](feature.md#row-filters-and-templates)
for aggregate and temporal operands.

## Conditions

Use an expression string or a mapping with exactly one operator. `all` and `any` take nonempty sequences
of conditions. `not` takes a sequence containing exactly one condition.
Groups may nest. Reject unknown keys with `E_UNKNOWN_FIELD`. A Ruleset
conclusion uses this same condition form in its restricted scope.

```yaml
when:
  all:
    - exists(facts.amount)
    - facts.amount > 1000
    - any:
        - facts.country in ["US", "CA"]
        - facts.email in list.review
```

Evaluate left to right. `all` and `&&` stop at the first false operand,
`any` and `||` at the first true one. Skipped operands perform no work,
including provider calls. `not` negates its only child. Compile and
type-check every operand, even when unreachable.

Use a `not` group for logical negation. To negate a conjunction or disjunction,
put the entire `all` or `any` group inside the one-element sequence.

```yaml
when:
  not:
    - all:
        - facts.manual
        - facts.approved
```

Write conjunctions as `all` and disjunctions as `any`. The expression grammar
still accepts `&&`, `||` and unary `!` for compatibility. In a legacy expression,
`&&` binds more tightly than `||`. Preserve that grouping during migration. A leading
`!` in a plain YAML scalar introduces a tag, so legacy expressions beginning
with it require quotes. Keep `!=`, `not in` and `not contains` as binary operators.

## Operator precedence

The grammar proceeds from lowest to highest precedence. Binary operators
at the same level associate left to right. Braces mean repetition and
brackets mean an optional element. Quoted punctuation is literal.

```text
expression = and { "||" and }
and        = equality { "&&" equality }
equality   = relation [ ("==" | "!=") relation ]
relation   = sum [ ordering sum | prefix sum | containment sum | membership collection | "regex" string ]
           | array containment sum
ordering   = "<" | "<=" | ">" | ">="
prefix     = "starts_with" | "ends_with"
containment = "contains" | "not contains"
membership = "in" | "not in" | "not_in"
collection = array | "facts." path | "list." path
array      = "[" [item { "," item }] "]"
item       = ["-"] number | string | boolean
sum        = product { ("+" | "-") product }
product    = unary { ("*" | "/" | "%") unary }
unary      = ("!" | "-") unary | primary
primary    = number | string | boolean | "null" | path | "(" expression ")"
           | "exists" "(" ("facts." | "vars.") path ")"
           | function "(" argument ["," argument] ")"
argument   = expression | array
path       = identifier { "." identifier | "[" index "]" }
index      = "0" | nonzero { digit }
boolean    = "true" | "false"
number     = ("0" | nonzero {digit}) ["." digits] [("e" | "E") ["+" | "-"] digits]
```

`digit` is ASCII 0–9, `nonzero` is 1–9 and `digits` is one or more digits.
A decimal point or exponent denotes binary64, otherwise the literal is
an exact integer. Reject leading zeroes, chained comparisons at the same
level and bare `null`. Use separate comparisons in an
`all` group, or explicit parentheses for a Boolean comparison. An `identifier` matches
`^[A-Za-z_][A-Za-z0-9_]*$`. Paths are case-sensitive and must resolve in
scope. Only a scored Ruleset conclusion can use the bare name `total_score`.
Other bare field names are invalid. `exists` tests one declared fact path
or defined variable for presence. Use the unquoted token `null` only in
[numeric operations](#null-arithmetic) and [comparisons](#null-comparisons).

[External reads](context.md#external-reads) follow the same path and
short-circuit rules. Require a presence or coverage guard where applicable.
After the [authors Graph step](graph.md#declaration), use
`all: [results.authors.status == "COMPLETED", graph.authors.complete, graph.authors.count >= 2]`.
A failed or skipped step exposes no coverage flag. An incomplete traversal
exposes no count. Each guard protects the next read.

Write expression string literals with double quotes, as in `facts.country == "US"`.
The grammar also accepts single quotes. Both styles accept
`\\`, `\"`, `\'`, `\/`, `\n`, `\r`, `\t`, `\b`, `\f` and `\uXXXX`
(four hexadecimal digits, including surrogate pairs). Decode YAML before
expression escapes. Operators inside a string are literal.

## Built-in functions

The 16 names below are case-sensitive. The `function` production above
covers every row except `exists`, which has its own path production.
Use calls in ordinary expressions, including a `when` or a single
`${expression}` substitution. Nested calls are valid. An array literal is
valid as an argument only where a signature accepts an array. A function
does not expand the [scope](context.md#expression-scope) of a field or
turn a path-only position into an expression. [Feature formulas](feature.md#expression)
accept only the eight numeric functions.

Check every call at compilation, including skipped branches. Report
`E_INVALID_REF` for unknown names, invalid paths or unavailable references.
Report `E_TYPE` for incorrect arity or known incompatible argument types.
Check dynamic values at execution. Evaluate arguments once, left to right,
before applying the function. A skipped call evaluates no arguments.
A failed argument stops evaluation and propagates its error. Numeric
functions propagate null. Other value arguments reject null with `E_TYPE`. No call catches a missing
value, a provider failure or an arithmetic error.

### Presence

`exists(path) -> BOOLEAN` tests one declared `facts` or `vars` path.
It inspects presence without requiring an ordinary read of the final
value. An absent optional field, unassigned variable, absent child or
out-of-range index gives false. Present values include zero, false,
empty strings, empty arrays and an explicitly null variable. A wrong
container type raises `E_TYPE`. Request values must still pass the
[input contract](context.md). Expressions such as `exists(trim(facts.text))`
and references such as `exists(feature.score)` are invalid.

```yaml
when:
  all:
    - exists(facts.text)
    - length(trim(facts.text)) > 0
```

### Numeric functions

Each non-null argument must be an `INTEGER` or a finite `NUMBER`. A null
argument makes the result null, including for `min` and `max`. For `min` and
`max` both integer operands give an integer. Any `NUMBER` operand gives
a `NUMBER`, even when the selected operand is an integer or the two
values compare equal. Integer `-0` evaluates as `0`. The sign of floating
zero (`-0.0`) is normalized to positive zero (`0.0`) across literals,
arithmetic, aggregates, numeric function results and string interpolation.

| Call | Result type | Value | Example |
|---|---|---|---|
| `min(a, b)` | As above | Smaller value | `min(5, 2.0)` gives `2.0` |
| `max(a, b)` | As above | Larger value | `max(-2, 0)` gives `0` |
| `abs(x)` | Same as `x` | Absolute value | `abs(-2.5)` gives `2.5` |
| `sqrt(x)` | `NUMBER` | Nonnegative square root | `sqrt(9)` gives `3.0` |
| `ceil(x)` | `INTEGER` | Least integer at least `x` | `ceil(-2.8)` gives `-2` |
| `floor(x)` | `INTEGER` | Greatest integer at most `x` | `floor(-2.2)` gives `-3` |
| `round(x)` | `INTEGER` | Nearest integer, ties away from zero | `round(-2.5)` gives `-3` |
| `trunc(x)` | `INTEGER` | Drop the fractional part toward zero | `trunc(-2.8)` gives `-2` |

Apply rounding to the evaluated operand. `E_NUMBER_OVERFLOW` covers
`sqrt` of a negative number and any integer result outside the
[exact range](context.md#numeric-values). No saturation or wrapping
is permitted. To set an integer value after division, choose a rounding
rule explicitly.

```yaml
set:
  vars.offer_cents: "${min(facts.requested_cents, floor(facts.income_cents * 35 / 100))}"
```

### Text functions

Each call takes one `STRING`. Use Unicode 17.0.0 default case conversion and
the Unicode `White_Space` property, independent of the machine locale.
Preserve the input's normalization form unless changed by the mapping
itself. Case conversion can change the number of scalar values.

| Call | Result type | Value | Example |
|---|---|---|---|
| `length(s)` | `INTEGER` | Count Unicode scalar values, including combining marks | `length("汉🦀")` gives `2` |
| `trim(s)` | `STRING` | Remove leading and trailing whitespace | `trim("  a b  ")` gives `"a b"` |
| `lower(s)` | `STRING` | Convert to lowercase | `lower("ABC")` gives `"abc"` |
| `upper(s)` | `STRING` | Convert to uppercase | `upper("ß")` gives `"SS"` |

`length("")` is zero. `length("e\u0301")` is two. The precomposed
`length("é")` is one. String comparisons remain case-sensitive.

### Array functions

Accept scalar array literals, declared fact arrays and in-scope dynamic
arrays. Use the [membership](#membership) element rules. Validate all
elements, even after an early match or when the other array is empty.
Both arrays must have compatible element types. A literal empty array
has no element constraint. A typed empty array retains its declared type
during static checking. Reject null elements, nested arrays, objects and
incompatible types with `E_TYPE`. A named List is a lookup target and
cannot be passed as an array.

| Call | Result type | Value | Example |
|---|---|---|---|
| `size(a)` | `INTEGER` | Number of elements, including duplicates | `size([1, 1])` gives `2` |
| `intersects(a, b)` | `BOOLEAN` | At least one common element | `intersects([1], [1.0, 2])` gives true |
| `subset(a, b)` | `BOOLEAN` | Every element of `a` occurs in `b` | `subset(["r", "w"], ["r"])` gives false |

Both predicates ignore order and repetition. An empty array intersects
nothing. The empty array is a subset of every compatible array. Equal
sets are subsets of each other. Require a separate size check if an empty
request must fail.

```yaml
when:
  all:
    - size(facts.requested_permissions) > 0
    - subset(facts.requested_permissions, facts.parent_permissions)
```

## Types and errors

Reject incompatible operands with `E_TYPE`. No implicit parsing or
truthiness applies. Integer and number operands can participate in the
same arithmetic or comparison because every allowed integer is exactly
representable in binary64. Evaluate binary operands left to right.

- `!`, `&&` and `||` require Booleans. Equality compares compatible scalars.
  Ordering, unary minus and arithmetic require numbers for non-null operands and follow
  the [numeric rules](context.md#numeric-values).
- Division yields a binary64 number. Nonfinite arithmetic results raise
  `E_NUMBER_OVERFLOW`. Division or remainder by zero raises `E_DIVISION_BY_ZERO`.
  Guard a divisor explicitly, as in `all: [facts.n != 0, facts.amount / facts.n > 10]`.

For `%`, truncate the mathematical quotient toward zero. The remainder
has the dividend’s sign or is zero, so `-7 % 3` is `-1`. Round binary64
results to nearest, ties to even, after each operation. Reject nonfinite
values. An integer result outside the exact range fails before conversion.

### Null arithmetic

In any expression, unary minus, `+`, `-`, `*`, `/`, `%` and
[numeric functions](#numeric-functions) produce null if any operand or
argument is null. For example, `null * 5`, `100 - null`, `null / 5`,
`5 / null` and `round(null)` all produce null.

Evaluate each operand once, left to right, and validate every non-null
operand. Null does not suppress a type error, a missing input, a failed
query or an error evaluating a nested expression. In ordinary expressions
a zero divisor still raises `E_DIVISION_BY_ZERO`, even in `null / 0` or
`null % 0`. In a [Feature formula](feature.md#expression), division or
remainder by zero produces null.

### Operand and result types

| Operators | Operands | Result |
|---|---|---|
| `!`, `&&`, logical OR | Boolean | Boolean |
| `==`, `!=` | Compatible scalars or a [null comparison](#null-comparisons) | Boolean |
| `<`, `<=`, `>`, `>=` | Numbers or [null](#null-comparisons) | Boolean |
| Unary `-` and binary `+`, `-`, `*`, `%` | Numeric or null | Null on null input, otherwise integer for integer operands and number for other inputs |
| `/` | Numeric or null | Number or null |
| `contains`, `not contains` | String and substring, or scalar array and compatible scalar | Boolean |
| `starts_with`, `ends_with`, `regex` | Strings, with a literal pattern for `regex` | Boolean |
| `in`, `not in`, `not_in` | Compatible literal array, declared fact array or named [List](list.md) on the right | Boolean |
| `exists` | Declared fact or variable path | Boolean |

### Membership

Compare a scalar with each element using scalar equality. Literal arrays
must be homogeneous. For a [fact array](context.md#scalar-arrays) check
the declared element type even when the array is empty. Allow compatible
numeric types. Reject mixed types, nulls, nested arrays, objects and
nonfinite elements. Duplicates have no effect.

For an array `a` and a compatible scalar `x`, `a contains x` tests for an
equal element. It yields the same Boolean as `x in a` where both forms are
valid. `a not contains x` negates a successful test. For an empty array,
`contains` and `in` return false and both negative forms return true.
`not_in` remains an alias for `not in`. Write `not contains` as two words
forming one comparison operator at the same precedence as `in`.

Evaluate operands in source order. Check dynamic values at evaluation,
including all elements of a dynamically supplied array. Invalid operand
types raise `E_TYPE` even for negation. A string array containing only
`"administrator"` fails the test for the element `"admin"`.

```yaml
when:
  all:
    - exists(facts.roles)
    - facts.roles contains "admin"
    - facts.roles not contains "suspended"
    - facts.country in ["US", "CA"]
```

A present array requires no lookup. Use `in` or `not in` with a named
[List](list.md) on the right. Each List uses its own
matching rules. Negation applies only after a successful lookup.

### Null comparisons

A comparison accepts a null literal or a value that evaluated to null on
either side. Evaluate both operands in source order. A null operand cannot
suppress a failed read or a type error in the other operand.

| Operands | `==` | `!=` | `<`, `<=`, `>`, `>=` |
|---|---|---|---|
| Both null | true | false | false |
| One null and one number | false | true | false |
| One null and a string or Boolean | false | true | Type error |

For example, `null == null` is true. No conversion to zero, an empty
string or a Boolean occurs. With a null score, both `feature.score >= 70`
and `feature.score < 70` are false. Negating one test therefore differs
from using the opposite ordering operator. Use `feature.score == null`
when absence needs its own outcome.

```yaml
when: feature.credit_score >= 700
```

In `facts.amount >= feature.mean * 5`, a null mean makes the product null
and the comparison false. Use an explicit null test if missing history
requires a separate business outcome. Arrays and objects
remain invalid comparison operands except for the whole-output check below.

For [Service, Model or Graph outputs](service.md#typed-response-fields),
a direct `== null` or `!= null` test also permits the whole response object.
`service.check.score == null` succeeds when the reached call failed.
A successful call must satisfy its response contract.

A declared `vars` path tested with `== null` or `!= null` may be
unassigned. A missing path segment or out-of-range index also counts as
absent. The result is the same with the operands reversed.

| State of `vars.limit` | `vars.limit == null` | `vars.limit != null` | `exists(vars.limit)` |
|---|---|---|---|
| Never assigned | true | false | false |
| Present with value null | true | false | true |
| Present with a non-null scalar, including zero | false | true | true |

```yaml
when:
  all:
    - vars.limit != null
    - vars.limit > 0
```

The non-null branch establishes presence for subsequent reads of that
path. This also applies after a failed `vars.limit == null` test. Use
`exists` when a present null must be distinguished from absence.

Only this direct comparison permits an absent variable. An undeclared
variable, a misspelled mapped key or an unguarded read in an expression
such as `vars.limit + 1 != null` remains invalid. Traversal through a
value of the wrong type still raises `E_TYPE`. Guard optional facts with
`exists`. Other namespaces retain their scope, presence and completion
requirements. Unhandled provider errors still propagate.

The null literal cannot stand alone, enter a literal array or serve as a
direct assignment or return value. In YAML, `when: null` is invalid.
A computed null may flow to a destination that permits null. Two non-null
dynamic operands still require compatible scalar types.

### Missing and dynamic values

Check statically known types during compilation. When a binding supplies
a value of unknown type, check it at the operation that consumes it.
A null in a position that requires a non-null value raises `E_TYPE`.
For example, `length(feature.customer_name)` fails on a null name.
No implicit zero, false or empty string is substituted. The explicit
null rules for [Feature formulas](feature.md#expression), [List queries](list.md#matching)
and [Service parameters](service.md#parameters) apply in those contexts.

| Invalid expression | Reason or repair |
|---|---|
| `exists(feature.customer_score)` | Only `facts` and `vars` admit presence tests. Test a nullable value with `feature.customer_score != null`. |
| `facts.amount == "100"` for a numeric field | Compare with `100`. Strings are never parsed as numbers. |
| `facts.country in ["US", 1]` | Literal membership arrays must be homogeneous. |
| `facts.roles contains 1` for a string array | The element type must be compatible with the scalar. |
| `facts.name regex facts.pattern` | A regex requires a literal pattern. |
| `not: facts.enabled` | Use `not: [facts.enabled]` as a condition group. |

## String operators

With a string on the left, `contains` searches for a substring and
`not contains` negates that search. Both require a string on the right.
`starts_with` and `ends_with` also require two strings. Match case-sensitive
Unicode text without normalization. Every string contains the empty string.
See [membership](#membership) for array operands.

`regex` follows Rust regex 1.13.2 search semantics with Unicode 16.0.0
character tables and a literal Unicode pattern. For example, `\d` matches
`٣` and `[0-9]` does not. Case conversion and regex case folding use their
respective tables. Keep these results independent of the host locale.
Use `^` and `$` for a whole-string match and `(?i)` for case-insensitive matching. An empty
pattern matches. Reject dynamic patterns, look-around and backreferences.
Compile patterns even in skipped operands.

Use a plain YAML condition with doubled backslashes inside its expression
string. The expression decoder consumes one layer of escaping.

```yaml
when: facts.note regex "\\bhold\\b"
```

This matches the word `hold`. A single `\b` in the expression string
means backspace. Write `\\d` for a regex digit. A List pattern supplied
directly by the provider has no expression-string decoding layer.

## Limits

| Constraint | Failure |
|---|---|
| Malformed tokens, unknown escapes, unterminated strings | `E_INVALID_EXPRESSION` |
| More than 4096 tokens, 128 levels of nested grouping or AST depth (root at one, including flat binary chains) or 1024 literal array items | `E_EXPRESSION_LIMIT` |
| Invalid regex, more than 4096 UTF-8 pattern bytes or more than 64 syntax nesting levels | `E_INVALID_REGEX` |

Limits apply to source expressions before optimization.
Report exhausted host execution budgets as
[`E_EXECUTION_LIMIT`](errors.md#execution).
