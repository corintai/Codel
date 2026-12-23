use super::*;
use eval::{apply, lookup, render};
use Operator::*;

#[test]
fn integer_overflow_is_detected_before_float_conversion() {
    for (a, op, b) in [
        (MAX_INT, Add, 1),
        (-MAX_INT, Sub, 1),
        (MAX_INT, Mul, MAX_INT),
    ] {
        let error = apply(&json!(a), op, &json!(b), false).unwrap_err();
        assert_eq!(error.code, "E_NUMBER_OVERFLOW");
    }
    assert_eq!(
        apply(&json!(MAX_INT - 1), Add, &json!(1), false).unwrap(),
        MAX_INT
    );
}

#[test]
fn division_and_mixed_arithmetic_produce_finite_binary64() {
    for (a, op, b) in [(json!(8), Div, json!(2)), (json!(2.0), Mul, json!(2))] {
        let value = apply(&a, op, &b, false).unwrap();
        assert!(value.is_f64());
        assert_eq!(value, json!(4.0));
    }
    let error = apply(&json!(f64::MAX), Mul, &json!(2), false).unwrap_err();
    assert_eq!(error.code, "E_NUMBER_OVERFLOW");
}

#[test]
fn remainder_takes_the_dividends_sign() {
    for (a, b, expected) in [(-7, 3, -1), (7, -3, 1), (-7, -3, -1), (-6, 3, 0)] {
        assert_eq!(apply(&json!(a), Mod, &json!(b), false).unwrap(), expected);
        assert_eq!(
            apply(&json!(a as f64), Mod, &json!(b), false).unwrap(),
            json!(expected as f64)
        );
    }
}

#[test]
fn zero_divisors_are_errors_except_in_feature_formulas() {
    for op in [Div, Mod] {
        for zero in [json!(0), json!(-0.0)] {
            assert_eq!(
                apply(&json!(5), op, &zero, false).unwrap_err().code,
                "E_DIVISION_BY_ZERO"
            );
            assert_eq!(apply(&json!(5), op, &zero, true).unwrap(), V::Null);
        }
    }
}

#[test]
fn null_comparisons_are_symmetric_and_still_validate_the_other_operand() {
    for op in [Lt, Le, Gt, Ge] {
        for x in [V::Null, json!(0), json!(-1), json!(1.5)] {
            assert_eq!(apply(&V::Null, op, &x, false).unwrap(), false);
            assert_eq!(apply(&x, op, &V::Null, false).unwrap(), false);
        }
        for x in [
            json!("1"),
            json!(false),
            json!({}),
            json!([]),
            json!(MAX_INT + 1),
        ] {
            assert_eq!(apply(&V::Null, op, &x, false).unwrap_err().code, "E_TYPE");
            assert_eq!(apply(&x, op, &V::Null, false).unwrap_err().code, "E_TYPE");
        }
    }
    for x in [V::Null, json!(0), json!(false), json!("")] {
        assert_eq!(apply(&x, Eq, &V::Null, false).unwrap(), x.is_null());
        assert_eq!(apply(&V::Null, Ne, &x, false).unwrap(), !x.is_null());
    }
}

#[test]
fn arithmetic_propagates_null_without_masking_invalid_numbers_or_zero_divisors() {
    for formula in [true, false] {
        for op in [Add, Sub, Mul, Div, Mod] {
            for n in [V::Null, json!(3), json!(0.25)] {
                assert_eq!(apply(&V::Null, op, &n, formula).unwrap(), V::Null);
                assert_eq!(apply(&n, op, &V::Null, formula).unwrap(), V::Null);
            }
            for invalid in [json!(true), json!("1"), json!(MAX_INT + 1), json!([])] {
                assert_eq!(
                    apply(&V::Null, op, &invalid, formula).unwrap_err().code,
                    "E_TYPE"
                );
                assert_eq!(
                    apply(&invalid, op, &V::Null, formula).unwrap_err().code,
                    "E_TYPE"
                );
            }
        }
    }
    for op in [Div, Mod] {
        assert_eq!(
            apply(&V::Null, op, &json!(0), false).unwrap_err().code,
            "E_DIVISION_BY_ZERO"
        );
        assert_eq!(apply(&V::Null, op, &json!(0), true).unwrap(), V::Null);
    }
}

#[test]
fn equality_and_membership_never_coerce_strings_or_booleans() {
    for other in [json!("1"), json!(true)] {
        assert_eq!(
            apply(&json!(1), Eq, &other, false).unwrap_err().code,
            "E_TYPE"
        );
        assert_eq!(
            apply(&json!(1), In, &json!([other]), false)
                .unwrap_err()
                .code,
            "E_TYPE"
        );
    }
    assert_eq!(apply(&json!(1), In, &json!([1.0]), false).unwrap(), true);
    assert_eq!(apply(&json!(1), NotIn, &json!([]), false).unwrap(), true);
}

#[test]
fn lookup_distinguishes_absence_null_and_wrong_container_types() {
    let data = json!({"rows":[{"status":null}]});
    let get = |path: &str| {
        lookup(
            &data,
            &path.split('.').map(String::from).collect::<Vec<_>>(),
        )
    };
    assert_eq!(get("rows.[0].status").unwrap(), Some(&V::Null));
    assert_eq!(get("rows.[0].missing").unwrap(), None);
    assert_eq!(get("rows.[1].status").unwrap(), None);
    for path in ["rows.status", "rows.[0].[0]", "rows.[0].status.value"] {
        assert_eq!(get(path).unwrap_err().code, "E_TYPE");
    }
}

#[test]
fn interpolation_renders_scalars_without_evaluating_inserted_text() {
    for (v, s) in [
        (json!(false), "false"),
        (json!(42), "42"),
        (json!("${facts.x}"), "${facts.x}"),
    ] {
        assert_eq!(render(&v).unwrap(), s);
    }
    for value in [V::Null, json!([]), json!({})] {
        assert_eq!(render(&value).unwrap_err().code, "E_TYPE");
    }
}

#[test]
fn only_the_input_schema_gives_a_field_named_event_its_meaning() {
    let fields = json!({"event":{"type":"STRING","required":true}});
    check_fields(&fields, &json!({"event":"signed_in"})).unwrap();
    let wrapped = json!({"event":{"event":"signed_in"}});
    assert_eq!(
        check_fields(&fields, &wrapped).unwrap_err().code,
        "E_INPUT_SCHEMA"
    );
}

#[test]
fn input_contract_is_closed_at_every_object_level() {
    let fields = json!({"account":{"type":"OBJECT","required":true,"fields":{
        "ids":{"type":"ARRAY","required":true,"items":"INTEGER"},
        "verified":{"type":"BOOLEAN","required":false}
    }}});
    check_fields(&fields, &json!({"account":{"ids":[1,2]}})).unwrap();
    for bad in [
        json!({"account":{}}),
        json!({"account":{"ids":[],"extra":false}}),
        json!({"account":{"ids":[1,2.0]}}),
        json!({"account":{"ids":[MAX_INT+1]}}),
        json!({"account":{"ids":[],"verified":null}}),
        json!({"account":{"ids":[]},"extra":false}),
    ] {
        assert_eq!(
            check_fields(&fields, &bad).unwrap_err().code,
            "E_INPUT_SCHEMA",
            "{bad}"
        );
    }
}

fn request(id: &str) -> Call {
    Call {
        kind: "service".into(),
        id: id.into(),
        binding: "test".into(),
        declaration: V::Null,
        args: json!({}),
        as_of: 0,
    }
}

#[test]
fn parallel_provider_panic_is_isolated_to_the_failing_call() {
    let provider = |c: &Call| {
        if c.id == "fault" {
            panic!("simulated provider panic")
        }
        Ok(json!(c.id))
    };
    let replies = provider.parallel(&[request("first"), request("fault"), request("last")]);
    assert_eq!(replies[0], Ok(json!("first")));
    assert_eq!(replies[1].as_ref().unwrap_err().code, "E_PROVIDER");
    assert_eq!(replies[2], Ok(json!("last")));
}

#[test]
fn ordered_provider_keeps_callbacks_on_the_calling_thread() {
    let caller = std::thread::current().id();
    let seen = std::sync::Mutex::new(Vec::new());
    let provider = OrderedProvider(|c: &Call| {
        assert_eq!(caller, std::thread::current().id());
        seen.lock().unwrap().push(c.id.clone());
        Ok(json!(c.id))
    });
    let replies = provider.parallel(&[request("b"), request("a")]);
    assert_eq!(*seen.lock().unwrap(), ["b", "a"]);
    assert_eq!(replies, [Ok(json!("b")), Ok(json!("a"))]);
}

#[test]
fn concurrent_list_indexes_do_not_mix_matching_modes() {
    let list = StaticList::new(vec![json!("acct"), json!("^item[0-9]+$")]).unwrap();
    std::thread::scope(|scope| {
        for (mode, expected) in [
            ("PREFIX", [true, false]),
            ("EXACT", [false, false]),
            ("REGEX", [true, true]),
        ] {
            let list = &list;
            scope.spawn(move || {
                for _ in 0..8 {
                    let actual =
                        ["acct-7", "item9"].map(|s| list.matches(mode, &json!(s)).unwrap());
                    assert_eq!(actual, expected, "{mode}");
                }
            });
        }
    });
}

#[test]
fn numeric_operands_are_validated_before_conversion() {
    for n in [json!(MAX_INT + 1), json!(-MAX_INT - 1), json!(u64::MAX)] {
        for op in [Lt, Gt, Le, Ge, Add, Div, Mod, Mul, Sub] {
            for (a, b) in [(&n, &json!(1.0)), (&json!(1.0), &n)] {
                assert_eq!(apply(a, op, b, false).unwrap_err().code, "E_TYPE");
            }
        }
        let fields = json!({"a":{"type":"NUMBER"},"b":{"type":"ARRAY","items":"NUMBER"}});
        for mut data in [json!({"a":n}), json!({"b":[n]})] {
            decode_request(&fields, &mut data);
            assert_eq!(
                check_fields(&fields, &data).unwrap_err().code,
                "E_INPUT_SCHEMA"
            );
        }
    }
}

#[test]
fn containment_never_negates_type_errors_or_accepts_partial_matches() {
    for op in [Contains, NotContains] {
        for (left, right) in [
            (json!([1, null]), json!(1)),
            (json!(["yes", 1]), json!("yes")),
            (json!([[1]]), json!(1)),
            (json!([{}]), json!(false)),
            (json!([]), json!(null)),
            (json!("1"), json!(1)),
            (json!(1), json!(1)),
        ] {
            assert_eq!(apply(&left, op, &right, false).unwrap_err().code, "E_TYPE");
        }
        assert_eq!(
            apply(&json!(["administrator"]), op, &json!("admin"), false).unwrap(),
            op == NotContains
        );
    }
}

#[test]
fn in_validates_remaining_elements_and_zero_normalizes_in_render() {
    for op in [In, NotIn] {
        for rhs in [json!([1, null]), json!(["a", 1]), json!([1, {}])] {
            let lhs = if rhs[0].is_string() {
                json!("a")
            } else {
                json!(1)
            };
            assert_eq!(apply(&lhs, op, &rhs, false).unwrap_err().code, "E_TYPE");
        }
    }
    assert_eq!(number(-0.0).unwrap().to_string(), "0.0");
    assert_eq!(render(&json!(-0.0)).unwrap(), "0.0");
}
