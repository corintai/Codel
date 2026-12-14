# Codel expressions

[Scope](context.md#expression-scope) determines which references are valid.
A [condition](schema/common.json#/definitions/condition) returns a Boolean. Rule assignments and decision fields accept
[scalar literals or a single-key expression object](schema/common.json#/definitions/value).
[Feature arithmetic](feature.md#expression) and [row filters](feature.md#row-filters-and-templates)
have separate grammars.

## Choosing the value form

| Position | Form | Example |
|---|---|---|
| Registry, Rule, Pipeline, step guard where allowed, route or decision `when` | Boolean string or condition group | `when: facts.enabled` |
| Ruleset conclusion `when` | Boolean string only | `when: total_score >= 10` |
| Rule `set`, decision `results.set`, State `value` | Scalar literal or one-key expression object | `{expr: facts.amount + 1}` |
| Feature, Service or provider inputs | Resource-specific syntax | See [Feature templates](feature.md#row-filters-and-templates), [Service bindings](service.md#operation-defaults) and [external reads](context.md#external-reads). |

Quote an expression beginning with `!` to prevent YAML tag parsing, as
in `when: '!facts.disabled'`. `when: "true"` is a constant condition.
In a value position `true` is a Boolean, `"true"` is a string and
`{expr: "true"}` evaluates to a Boolean. A path written as a literal
string in `set` stays a string.

## Conditions

Use an expression string or a mapping with exactly one operator. `all` and `any` take nonempty sequences
of conditions. `not` takes a sequence containing exactly one condition.
Groups may nest. Reject unknown keys with `E_UNKNOWN_FIELD`. A Ruleset
conclusion accepts only an expression string.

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
equality   = operand { ("==" | "!=") operand }
operand    = relation | "null"
relation   = sum { compare sum | membership collection | "regex" string }
compare    = "<" | "<=" | ">" | ">=" | "contains" | "starts_with" | "ends_with"
membership = "in" | "not in" | "not_in"
collection = "[" [item { "," item }] "]" | "facts." path | "list." path
item       = ["-"] number | string | boolean
sum        = product { ("+" | "-") product }
product    = unary { ("*" | "/" | "%") unary }
unary      = ("!" | "-") unary | primary
primary    = number | string | boolean | path | "(" expression ")"
           | "exists" "(" ("facts." | "vars.") path ")"
path       = identifier { "." identifier }
boolean    = "true" | "false"
number     = digits ["." [digits]] [("e" | "E") ["+" | "-"] digits]
```

`digits` is one or more decimal digits. An `identifier` matches
`^[A-Za-z_][A-Za-z0-9_]*$`. Paths are case-sensitive and must resolve in
scope. Only a scored Ruleset conclusion can use the bare name `total_score`.
Other bare field names are invalid. `exists` tests one declared fact path
or defined variable for presence. The unquoted token `null` is reserved
for [null comparisons](#null-comparisons).

[External reads](context.md#external-reads) follow the same path and
short-circuit rules. Require a presence or coverage guard where applicable.
For example, `graph.authors.complete && graph.authors.count >= 2` skips
the count when the traversal is incomplete.

A `string` is a single- or double-quoted Unicode token. Both styles accept
`\\`, `\"`, `\'`, `\/`, `\n`, `\r`, `\t`, `\b`, `\f` and `\uXXXX`
(four hexadecimal digits, including surrogate pairs). Decode YAML before
expression escapes. Operators inside a string are literal.

## Types and errors

Reject incompatible operands with `E_TYPE`. No implicit parsing or
truthiness applies. Integer and number operands can participate in the
same arithmetic or comparison because every allowed integer is exactly
representable in binary64. Preserve the [unit rules](context.md#numeric-values).

- `!`, `&&` and `||` require Booleans. Equality compares compatible scalars.
  Ordering, unary minus and arithmetic require numeric operands and follow
  the [numeric and unit rules](context.md#numeric-values).
- Division yields a binary64 number. Nonfinite arithmetic results raise
  `E_NUMBER_OVERFLOW`. Division or remainder by zero raises `E_DIVISION_BY_ZERO`.
  Guard a divisor explicitly, as in `facts.n != 0 && facts.amount / facts.n > 10`.

### Operand and result types

| Operators | Operands | Result |
|---|---|---|
| `!`, `&&`, logical OR | Boolean | Boolean |
| `==`, `!=` | Compatible scalars or a [null comparison](#null-comparisons) | Boolean |
| `<`, `<=`, `>`, `>=` | Compatible numbers | Boolean |
| Unary `-` and binary `+`, `-`, `*`, `%` | Numeric, with compatible units for addition, subtraction and remainder | Integer for integer operands, otherwise number |
| `/` | Numeric | Number |
| `contains`, `starts_with`, `ends_with`, `regex` | Strings, with a literal pattern for `regex` | Boolean |
| `in`, `not in`, `not_in` | Compatible literal array, declared fact array or named [List](list.md) on the right | Boolean |
| `exists` | Declared fact or variable path | Boolean |

### Membership

Compare a scalar with each element using scalar equality. Literal arrays
must be homogeneous. For a [fact array](context.md#scalar-arrays) check
the declared element type even when the array is empty. Allow compatible
numeric types. Reject mixed types, nulls, nested arrays, objects and
nonfinite elements. Duplicates have no effect. For an empty array `in`
is false and `not in` is true. `not_in` aliases `not in`.

```yaml
when: exists(facts.roles) && "admin" in facts.roles
```

A present array requires no lookup. A named [List](list.md) uses its own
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
a missing source field after a successful mapping. A missing path,
bypassed call, incomplete observation or unhandled provider error never
becomes null. Require the usual scope, presence and completion proofs
before testing a value. Use `exists` for an optional fact or variable.
A present null at a Service-written variable path satisfies `exists`.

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
| `facts.name regex facts.pattern` | A regex requires a literal pattern. |
| `not: facts.enabled` | Use `not: [facts.enabled]` as a condition group or `'!facts.enabled'` as an expression. |

## String operators

`contains`, `starts_with` and `ends_with` take two strings, including field
values. Match case-sensitive Unicode text without normalization. An empty
needle matches every string.

`regex` follows Rust regex search semantics with a literal Unicode pattern.
Use `^` and `$` for a whole-string match and `(?i)` for case-insensitive matching. An empty
pattern matches. Reject dynamic patterns, look-around and backreferences.
Compile patterns even in skipped operands.

## Limits

| Constraint | Failure |
|---|---|
| Malformed tokens, unknown escapes, unterminated strings or more than 128 parser recursion levels (including grouping, unary and precedence descent) | `E_INVALID_EXPRESSION` |
| More than 4096 tokens, 128 AST levels (including flat binary chains) or 1024 literal array items | `E_EXPRESSION_LIMIT` |
| Invalid regex or more than 4096 pattern bytes, 64 syntax nesting levels or 1 MiB compiled size | `E_INVALID_REGEX` |

The shared regex cache holds at most 32 patterns with a 256 KiB DFA cache
per pattern. Validate jump targets and limit each program execution to
1,000,000 instructions including its decision block. Exceeding the budget
stops execution with [`E_EXECUTION_LIMIT`](errors.md#execution).
