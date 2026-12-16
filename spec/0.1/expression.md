# Codel expressions

[Scope](context.md#expression-scope) determines which references are valid.
A [condition](schema/common.json#/definitions/condition) returns a Boolean.
[Values](schema/common.json#/definitions/value) can be literals, typed
expressions or interpolated strings.

## Choosing the value form

| Position | Form | Example |
|---|---|---|
| Registry, Rule, Pipeline, step, route, conclusion or decision `when` | Bare Boolean expression or condition group | `when: facts.enabled` |
| [Table](table.md) cell | Wildcard or comparison with a scalar literal | `">= 750"` |
| Rule or Table `set`, decision `results.set`, State `value` | Scalar literal, expression or text | `vars.limit: ${facts.income * 3}` |
| Service operation and step `params` | JSON literal, expression or text | `customer_id: ${facts.customer.id}` |
| Feature dimension or Lookup key component | Literal or fact substitution subject to [key rules](feature.md#row-filters-and-templates) | `id: "${facts.id}"` under `by` |
| Feature formula or row predicate | [Feature grammar](feature.md#expression) | `where: status in facts.statuses` |
| State key, Graph start | Bare fact path | `key: facts.id` |
| [Model parameters](model.md#input-dependencies) | Bare scalar path in facts, Features or upstream Models | `frequency: feature.count` |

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
  using the shortest round-tripping decimal spelling. Null, arrays and
  objects in text raise `E_TYPE`. A whole expression may return them
  only where the destination permits them.
- Plain text stays literal. `vars.label` holds the text `facts.amount`.
  Write `$${` to emit a literal `${`. Thus `vars.example` holds the text
  `${facts.amount}`. Never scan inserted values again.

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

Keep conditions bare. Quote `when: "!facts.disabled"` to avoid a YAML
tag and `when: "true"` for a constant condition. The
[Service request body](service.md#http-request-mapping) uses resolved
parameter names in JSON slots. Escape literal substitutions in the parameter
value before inserting it into the body.

## Array indices

In expressions, index an array after a named field of `facts`, `vars` or
`service`. Use an unsigned decimal integer literal from 0 to 4294967295,
without leading zeros. Reject negative indices, computed indices and wildcards.
Facts have scalar array elements. Dynamic Service data can contain nested
arrays and objects, such as `service.lookup.items[0].score`. For optional
Service fields use [response mapping](service.md#output-scope).
`exists(service.lookup.items[0])` is invalid.

Guard optional elements with `exists(facts.scores[0])` or
`vars.items[0] != null`. An out-of-range index makes both tests false.
A direct read raises `E_MISSING_INPUT` for facts and `E_RESULT_UNAVAILABLE`
for other outputs. Indexing a non-array raises `E_TYPE`. A [Service mapping](service.md#http-response-mapping)
has its own missing-value rules. Bare binding paths retain their own grammar.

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

## Operator precedence

The grammar proceeds from lowest to highest precedence. Binary operators
at the same level associate left to right. Braces mean repetition and
brackets mean an optional element. Quoted punctuation is literal.

```text
expression = and { "||" and }
and        = equality { "&&" equality }
equality   = relation [ ("==" | "!=") (relation | "null") ]
           | "null" ("==" | "!=") relation
relation   = sum [ compare sum | containment sum | membership collection | "regex" string ]
           | array containment sum
compare    = "<" | "<=" | ">" | ">=" | "starts_with" | "ends_with"
containment = "contains" | "not contains"
membership = "in" | "not in" | "not_in"
collection = array | "facts." path | "list." path
array      = "[" [item { "," item }] "]"
item       = ["-"] number | string | boolean
sum        = product { ("+" | "-") product }
product    = unary { ("*" | "/" | "%") unary }
unary      = ("!" | "-") unary | primary
primary    = number | string | boolean | path | "(" expression ")"
           | "exists" "(" ("facts." | "vars.") path ")"
path       = identifier { "." identifier | "[" index "]" }
index      = "0" | nonzero { digit }
boolean    = "true" | "false"
number     = ("0" | nonzero {digit}) ["." digits] [("e" | "E") ["+" | "-"] digits]
```

`digit` is ASCII 0–9, `nonzero` is 1–9 and `digits` is one or more digits.
A decimal point or exponent denotes binary64, otherwise the literal is
an exact integer. Reject leading zeroes, chained comparisons at the same
level, bare `null` and `null == null`. Use separate comparisons joined
with `&&`, or explicit parentheses for a Boolean comparison. An `identifier` matches
`^[A-Za-z_][A-Za-z0-9_]*$`. Paths are case-sensitive and must resolve in
scope. Only a scored Ruleset conclusion can use the bare name `total_score`.
Other bare field names are invalid. `exists` tests one declared fact path
or defined variable for presence. The unquoted token `null` is reserved
for [null comparisons](#null-comparisons).

[External reads](context.md#external-reads) follow the same path and
short-circuit rules. Require a presence or coverage guard where applicable.
For example, `graph.authors.complete && graph.authors.count >= 2` skips
the count when the traversal is incomplete.

Write expression string literals with double quotes, as in `facts.country == "US"`.
The grammar also accepts single quotes. Both styles accept
`\\`, `\"`, `\'`, `\/`, `\n`, `\r`, `\t`, `\b`, `\f` and `\uXXXX`
(four hexadecimal digits, including surrogate pairs). Decode YAML before
expression escapes. Operators inside a string are literal.

## Types and errors

Reject incompatible operands with `E_TYPE`. No implicit parsing or
truthiness applies. Integer and number operands can participate in the
same arithmetic or comparison because every allowed integer is exactly
representable in binary64. Evaluate binary operands left to right.

- `!`, `&&` and `||` require Booleans. Equality compares compatible scalars.
  Ordering, unary minus and arithmetic require numeric operands and follow
  the [numeric rules](context.md#numeric-values).
- Division yields a binary64 number. Nonfinite arithmetic results raise
  `E_NUMBER_OVERFLOW`. Division or remainder by zero raises `E_DIVISION_BY_ZERO`.
  Guard a divisor explicitly, as in `facts.n != 0 && facts.amount / facts.n > 10`.

For `%`, truncate the mathematical quotient toward zero. The remainder
has the dividend’s sign or is zero, so `-7 % 3` is `-1`. Round binary64
results to nearest, ties to even, after each operation. Reject nonfinite
values. An integer result outside the exact range fails before conversion.

### Operand and result types

| Operators | Operands | Result |
|---|---|---|
| `!`, `&&`, logical OR | Boolean | Boolean |
| `==`, `!=` | Compatible scalars or a [null comparison](#null-comparisons) | Boolean |
| `<`, `<=`, `>`, `>=` | Compatible numbers | Boolean |
| Unary `-` and binary `+`, `-`, `*`, `%` | Numeric | Integer for integer operands, otherwise number |
| `/` | Numeric | Number |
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

Use `== null` or `!= null` to test the value of an evaluated operand.
Either side may be the null literal. The other side must be a value
expression. A successful read of null compares equal to null. Every
non-null scalar, including zero, `false`, `""` and the string `"null"`,
compares unequal. Reject arrays and objects. No conversion applies.

```yaml
when: feature.credit_score != null && feature.credit_score >= 700
```

A null score skips the ordering comparison. Both reads use the same
Feature observation. A mapped `service.check.score == null` can test
a missing source field after a successful mapping.

A declared `vars` path compared directly with the null literal may be
unassigned. A missing path segment or out-of-range index also counts as
absent. The result is the same with the operands reversed.

| State of `vars.limit` | `vars.limit == null` | `vars.limit != null` | `exists(vars.limit)` |
|---|---|---|---|
| Never assigned | true | false | false |
| Present with value null | true | false | true |
| Present with a non-null scalar, including zero | false | true | true |

```yaml
when: vars.limit != null && vars.limit > 0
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

The literal cannot stand alone, enter a literal array, serve as an arithmetic
operand or be assigned or returned. In YAML, `when: null` is invalid.
Comparing two dynamic operands without a null literal still requires
compatible scalars. Feature formulas use their own null propagation rules.

### Missing and dynamic values

Check statically known types during compilation. When a binding supplies
a value of unknown type, check it at the operation that consumes it.
A null, object or array in a scalar-only position raises `E_TYPE`.
In particular, `feature.customer_score >= 80` fails on a null score.
No implicit zero, false or empty string is substituted. The explicit
null rules for [Feature formulas](feature.md#expression), [List queries](list.md#matching)
and [Service parameters](service.md#operation-defaults) apply in those contexts.

| Invalid expression | Reason or repair |
|---|---|
| `exists(feature.customer_score)` | Only `facts` and `vars` admit presence tests. Test a nullable value with `feature.customer_score != null`. |
| `facts.amount == "100"` for a numeric field | Compare with `100`. Strings are never parsed as numbers. |
| `facts.country in ["US", 1]` | Literal membership arrays must be homogeneous. |
| `facts.roles contains 1` for a string array | The element type must be compatible with the scalar. |
| `facts.name regex facts.pattern` | A regex requires a literal pattern. |
| `not: facts.enabled` | Use `not: [facts.enabled]` as a condition group or `'!facts.enabled'` as an expression. |

## String operators

With a string on the left, `contains` searches for a substring and
`not contains` negates that search. Both require a string on the right.
`starts_with` and `ends_with` also require two strings. Match case-sensitive
Unicode text without normalization. Every string contains the empty string.
See [membership](#membership) for array operands.

`regex` follows Rust regex search semantics with a literal Unicode pattern.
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
