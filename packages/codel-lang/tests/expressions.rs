use codel_lang::{
    array_index, compile_regex, json, mapping_value, template, window_seconds, ExpressionParser,
    Part,
};

fn same_tree(source: &str, grouped: &str) {
    assert_eq!(
        ExpressionParser::parse(source).unwrap(),
        ExpressionParser::parse(grouped).unwrap(),
        "{source}"
    );
}

fn invalid(source: &str, code: &str) {
    assert_eq!(
        ExpressionParser::parse(source).unwrap_err().code,
        code,
        "{source}"
    );
}

#[test]
fn arithmetic_binds_before_comparison_and_boolean_operators() {
    same_tree(
        "!a || b && -c + d * e < f == g",
        "(!a) || (b && (((-c) + (d * e) < f) == g))",
    );
    same_tree("x - y - z", "(x - y) - z");
    same_tree("x / y % z", "(x / y) % z");
}

#[test]
fn comparisons_cannot_chain_at_the_same_precedence() {
    for s in ["a < b <= c", "a == b != c", "x in [1] in [2]"] {
        invalid(s, "E_INVALID_EXPRESSION");
    }
    same_tree("a < b && b <= c", "(a < b) && (b <= c)");
}

#[test]
fn membership_preserves_signed_literals_and_both_spellings() {
    same_tree(
        "facts.x not in [-1, 0, -1.5]",
        "facts.x not_in [-1, 0, -1.5]",
    );
    for s in [
        "a in [null]",
        "a in [facts.b]",
        "a in [[1]]",
        "a in [-true]",
    ] {
        invalid(s, "E_INVALID_EXPRESSION");
    }
}

#[test]
fn predicate_normalization_changes_only_the_operator() {
    let filter = ExpressionParser::predicate(r#"row.matches matches "^matches regex$""#).unwrap();
    assert_eq!(
        filter,
        ExpressionParser::parse(r#"row.matches regex "^matches regex$""#).unwrap()
    );
    assert!(ExpressionParser::predicate("name regex 'x'").is_err());
    invalid("name matches 'x'", "E_INVALID_EXPRESSION");
}

#[test]
fn indices_are_unsigned_canonical_and_limited_to_supported_namespaces() {
    assert_eq!(array_index("0"), Some(0));
    assert_eq!(array_index("4294967295"), Some(u32::MAX));
    for index in ["00", "+1", "-1", "1.0", "1e0", "4294967296", "*", "facts.i"] {
        invalid(&format!("facts.items[{index}]"), "E_INVALID_EXPRESSION");
    }
    for path in ["facts[0]", "state.a[0]", "results.step[0]", "feature.x[0]"] {
        invalid(path, "E_INVALID_EXPRESSION");
    }
    ExpressionParser::parse("service.lookup.items[4294967295].score").unwrap();
}

#[test]
fn mapping_preserves_explicit_null_and_missing_values_but_rejects_invalid_paths() {
    let response = json!({"rows":[[{"score":42}, {"score":null}]]});
    assert_eq!(mapping_value(&response, "rows[0][0].score").unwrap(), 42);
    for path in ["rows[0][1].score", "rows[1][0].score", "absent.value"] {
        assert!(mapping_value(&response, path).unwrap().is_null());
    }
    for path in [
        "$.rows",
        "rows..score",
        "rows[01]",
        "rows[*]",
        "rows[0]x",
        "rows[0",
    ] {
        assert!(mapping_value(&response, path).is_err(), "{path}");
    }
}

#[test]
fn template_escapes_and_quoted_braces_do_not_split_expressions() {
    let parts = template(r#"$${x} = ${ facts.a == "}" }${facts.b}"#).unwrap();
    assert!(
        matches!(parts.as_slice(), [Part::Literal(a), Part::Expr(b), Part::Expr(c)]
        if a == "${x} = " && b == r#"facts.a == "}""# && c == "facts.b")
    );
    for s in ["${x", "${${x}}", "${'unclosed}", "${x + {y}}"] {
        assert_eq!(template(s).unwrap_err().code, "E_INVALID_EXPRESSION");
    }
}

#[test]
fn literal_arrays_allow_exactly_1024_elements() {
    let items = vec!["1"; 1024].join(",");
    ExpressionParser::parse(&format!("a in [{items}]")).unwrap();
    invalid(&format!("a in [{items},1]"), "E_EXPRESSION_LIMIT");
}

#[test]
fn flat_expressions_are_limited_by_tree_depth() {
    let chain = vec!["1"; 128].join("+");
    ExpressionParser::parse(&chain).unwrap();
    invalid(&format!("{chain}+1"), "E_EXPRESSION_LIMIT");
}

#[test]
fn regex_limit_counts_utf8_bytes() {
    let pattern = "界".repeat(1365) + "a";
    compile_regex(&pattern).unwrap();
    assert_eq!(
        compile_regex(&(pattern + "b")).unwrap_err().code,
        "E_INVALID_REGEX"
    );
}

#[test]
fn time_windows_distinguish_months_and_minutes_and_check_overflow() {
    assert_eq!(window_seconds("2min").unwrap(), 120);
    assert!(window_seconds("2mo").is_err());
    assert_eq!(window_seconds("1w").unwrap(), 7 * 86400);
    for window in [
        "0s",
        "01min",
        "1m",
        "1M",
        "last_2min",
        "-1d",
        "1.5h",
        "60",
        "2ms",
        "9223372036854775807w",
    ] {
        assert_eq!(
            window_seconds(window).unwrap_err().code,
            "E_INVALID_STRUCTURE"
        );
    }
}

#[test]
fn grouping_and_ast_limits_are_independent() {
    for n in [127, 128, 129] {
        let grouped = format!("{}true{}", "(".repeat(n), ")".repeat(n));
        for prefix in ["", "false || ", &"!".repeat(127)] {
            let expression = format!("{prefix}{grouped}");
            if n > 128 {
                invalid(&expression, "E_EXPRESSION_LIMIT");
            } else {
                ExpressionParser::parse(&expression).unwrap();
            }
        }
    }
    invalid(&format!("{}true", "!".repeat(128)), "E_EXPRESSION_LIMIT");
}

#[test]
fn token_limit_is_independent_of_ast_and_array_size() {
    // f(1,...,1) has 2n+2 tokens and an AST depth of two.
    let source = format!("f({})", vec!["1"; 2047].join(","));
    ExpressionParser::parse(&source).unwrap();
    invalid(&format!("!{source}"), "E_EXPRESSION_LIMIT");
}

#[test]
fn nested_calls_stop_at_the_ast_limit() {
    for depth in [127, 128, 256] {
        let src = format!("{}true{}", "f(".repeat(depth), ")".repeat(depth));
        if depth == 127 {
            ExpressionParser::parse(&src).unwrap();
        } else {
            invalid(&src, "E_EXPRESSION_LIMIT");
        }
    }
}

#[test]
fn regex_syntax_nesting_allows_exactly_sixty_four_levels() {
    let pattern = |n| format!("{}a{}", "(".repeat(n), ")".repeat(n));
    compile_regex(&pattern(64)).unwrap();
    assert_eq!(
        compile_regex(&pattern(65)).unwrap_err().code,
        "E_INVALID_REGEX"
    );
}

#[test]
fn contains_and_not_contains_are_single_relations() {
    use codel_lang::{Expression, Operator};
    for (operator, expected) in [
        ("contains", Operator::Contains),
        ("not contains", Operator::NotContains),
        ("not   contains", Operator::NotContains),
    ] {
        let text = format!("facts.ids {operator} facts.n + 1");
        let Expression::Binary(_, op, _) = ExpressionParser::parse(&text).unwrap() else {
            panic!("expected a comparison");
        };
        assert_eq!(op, expected);
        same_tree(
            &format!("{text} && facts.active"),
            &format!("({text}) && facts.active"),
        );
    }
    for expr in [
        "a contain b",
        "a not_contains b",
        "a not contains b in c",
        "a contains b not contains c",
    ] {
        invalid(expr, "E_INVALID_EXPRESSION");
    }
}
