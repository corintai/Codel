//! Cross the public C boundary with real JSON and release each returned buffer.
use super::*;

fn invoke(raw: &str, callback: Option<Callback>) -> Value {
    let input = CString::new(raw).unwrap();
    // SAFETY: input lives for the entire synchronous call. Copy the reply
    // before freeing it, even when its JSON turns out to be invalid.
    let bytes = unsafe {
        let ptr = codel_invoke(input.as_ptr(), callback, 0);
        assert!(!ptr.is_null());
        let bytes = CStr::from_ptr(ptr).to_bytes().to_vec();
        codel_free(ptr);
        bytes
    };
    serde_json::from_slice(&bytes).unwrap()
}

fn call(req: Value) -> Value {
    invoke(&req.to_string(), None)
}

fn with_policy(test: impl FnOnce(u64)) {
    let root = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/policies/parallel-table"
    );
    let handle = call(json!({"op":"compile","root":root}))["ok"]["handle"]
        .as_u64()
        .unwrap();
    test(handle);
    assert_eq!(
        call(json!({"op":"close","handle":handle})),
        json!({"ok":null})
    );
}

extern "C" fn reply(_: usize, request: *const c_char, sink: *mut c_void) {
    // SAFETY: the ABI supplies a live JSON request and a callback-scoped sink.
    let req = unsafe { CStr::from_ptr(request) };
    let op = serde_json::from_slice::<Value>(req.to_bytes()).unwrap_or_default();
    let response = match op["args"]["operation"].as_str() {
        Some("credit") => c"{\"ok\":{\"status\":200,\"body\":{\"score\":750}}}",
        Some("income") => c"{\"ok\":{\"status\":200,\"body\":{\"monthly\":20000}}}",
        _ => c"{\"error\":\"E_BINDING\"}",
    };
    // SAFETY: the response is a static C string. The sink never leaves this call.
    unsafe { codel_reply(sink, response.as_ptr()) }
}

#[test]
fn invalid_requests_and_out_of_range_handles_return_diagnostics() {
    for raw in [
        "{",
        "null",
        "{}",
        r#"{"op":"validate"}"#,
        r#"{"op":"execute","handle":4294967296}"#,
    ] {
        let result = invoke(raw, None);
        assert_eq!(result["error"]["code"], "E_SDK", "{raw}");
        assert!(result.get("ok").is_none());
    }
}

#[test]
fn validation_distinguishes_source_errors_from_wire_errors() {
    let source = include_str!("../../../tests/policies/parallel-table/registry.yaml");
    assert_eq!(
        call(json!({"op":"validate","source":source})),
        json!({"ok":2})
    );
    let bad = source.replace("codel: \"0.1\"", "codel: 0.1");
    let error = call(json!({"op":"validate","source":bad}));
    assert_eq!(error["error"]["code"], "E_INVALID_VERSION");
    assert_eq!(error["error"]["operation"], "validate");
}

#[test]
fn batch_requires_an_array_and_preserves_request_order() {
    with_policy(|id| {
        let mut req = json!({"op":"execute_batch","handle":id,"as_of":0,"facts":{"amount":0}});
        assert_eq!(call(req.clone())["error"]["code"], "E_SDK");
        req["facts"] = json!([{"amount":0},{"amount":1}]);
        let result = invoke(&req.to_string(), Some(reply));
        assert_eq!(
            result["ok"],
            json!([{"outcome":"REVIEW"},{"outcome":"APPROVE","set":{"limit":500000}}])
        );
    });
}

#[test]
fn record_replays_from_object_or_string_without_live_callbacks() {
    with_policy(|id| {
        for op in ["record", "record_json"] {
            let req = json!({"op":op,"handle":id,"as_of":42,"facts":{"amount":1}});
            let record = invoke(&req.to_string(), Some(reply))["ok"].take();
            assert_eq!(record.is_string(), op == "record_json");
            let result = call(json!({"op":"replay","handle":id,"record":record}));
            assert_eq!(
                result["ok"],
                json!({"outcome":"APPROVE","set":{"limit":500000}})
            );
        }
        let malformed = call(json!({"op":"replay","handle":id,"record":"{"}));
        assert_eq!(malformed["error"]["code"], "E_SDK");
    });
}

#[test]
fn absent_binding_and_missing_callback_reply_are_distinct() {
    extern "C" fn silent(_: usize, _: *const c_char, _: *mut c_void) {}
    with_policy(|id| {
        let req = json!({"op":"execute","handle":id,"as_of":0,"facts":{"amount":1}}).to_string();
        assert_eq!(invoke(&req, None)["error"]["code"], "E_BINDING");
        assert_eq!(invoke(&req, Some(silent))["error"]["code"], "E_PROVIDER");
    });
}

#[test]
fn parallel_responses_resume_in_order_and_consume_the_token() {
    with_policy(|id| {
        let start = call(json!({"op":"start","handle":id,"as_of":0,"facts":{"amount":1}}));
        let pending = &start["ok"];
        assert_eq!(pending["call"]["args"]["operation"], "credit");
        assert_eq!(pending["siblings"][0]["args"]["operation"], "income");
        let resume = json!({"op":"resume","handle":id,"pending":pending["pending"],"responses":[
            {"error":"E_TIMEOUT"},{"ok":{"status":200,"body":{"monthly":20000}}}
        ]});
        assert_eq!(
            call(resume.clone())["ok"]["result"],
            json!({"outcome":"REVIEW"})
        );
        assert_eq!(call(resume)["error"]["code"], "E_SDK");
    });
}

#[test]
fn oversized_handle_cannot_alias_a_live_policy() {
    with_policy(|id| {
        let mut req = json!({"op":"execute","handle":id,"facts":{"amount":0},"as_of":0});
        assert_eq!(call(req.clone())["ok"]["outcome"], "REVIEW");
        req["handle"] = json!(id + (1_u64 << 32));
        assert_eq!(call(req)["error"]["code"], "E_SDK");
    });
}

#[test]
fn invalid_resume_envelopes_consume_one_token_without_advancing() {
    with_policy(|id| {
        for mut req in [
            json!({}),
            json!({"response":null}),
            json!({"response":{}}),
            json!({"response":{"ok":null,"error":"E_TIMEOUT"}}),
            json!({"response":{"ok":1},"responses":[]}),
            json!({"responses":[{"ok":null},{"error":false}]}),
            json!({"responses":[{"ok":null}]}),
        ] {
            let start = call(json!({"op":"start","handle":id,"as_of":0,"facts":{"amount":1}}));
            let token = &start["ok"]["pending"];
            assert!(token.is_number());
            req["op"] = json!("resume");
            req["handle"] = json!(id);
            req["pending"] = token.clone();
            assert_eq!(call(req)["error"]["code"], "E_SDK");
            assert_eq!(
                call(json!({"op":"cancel","handle":id,"pending":token}))["error"]["code"],
                "E_SDK"
            );
        }
    });
}

#[test]
fn both_parallel_responses_affect_the_decision() {
    with_policy(|id| {
        for (score, monthly, expected) in [
            (
                750,
                20000,
                json!({"outcome":"APPROVE","set":{"limit":500000}}),
            ),
            (
                750,
                19999,
                json!({"outcome":"APPROVE","set":{"limit":100000}}),
            ),
            (699, 20000, json!({"outcome":"REVIEW"})),
        ] {
            let start = call(json!({"op":"start","handle":id,"as_of":0,"facts":{"amount":1}}));
            let result = call(
                json!({"op":"resume","handle":id,"pending":start["ok"]["pending"],"responses":[
                    {"ok":{"status":200,"body":{"score":score}}},
                    {"ok":{"status":200,"body":{"monthly":monthly}}}
                ]}),
            );
            assert_eq!(result["ok"]["result"], expected);
        }
    });
}

#[test]
fn deferred_errors_preserve_provider_diagnostics() {
    with_policy(|id| {
        for code in [
            "E_BINDING",
            "E_AS_OF_UNAVAILABLE",
            "E_EXECUTION_LIMIT",
            "E_TRANSPORT",
            "E_PROVIDER",
        ] {
            let start = call(json!({"op":"start","handle":id,"as_of":0,"facts":{"amount":1}}));
            let result = call(
                json!({"op":"resume","handle":id,"pending":start["ok"]["pending"],"responses":[
                    {"error":code},{"ok":{"status":200,"body":{"monthly":20000}}}
                ]}),
            );
            if code == "E_TRANSPORT" {
                assert_eq!(result["ok"]["result"]["outcome"], "REVIEW");
            } else {
                assert_eq!(result["error"]["code"], code);
            }
        }
    });
}

#[test]
fn commit_conflict_and_lost_ack_are_distinct_across_the_abi() {
    let root = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/policies/case-review"
    );
    let id = call(json!({"op":"compile","root":root}))["ok"]["handle"]
        .as_u64()
        .unwrap();
    let facts: Value =
        serde_json::from_str(include_str!("../../../tests/bindings/request.json")).unwrap();
    for (code, want) in [
        ("E_STATE_CONFLICT", "E_STATE_CONFLICT"),
        ("E_TIMEOUT", "E_STATE_COMMIT"),
    ] {
        let mut step = call(json!({"op":"start","handle":id,"facts":facts,"as_of":0}));
        for _ in 0..2 {
            assert_eq!(step["ok"]["call"]["kind"], "state");
            step = call(
                json!({"op":"resume","handle":id,"pending":step["ok"]["pending"],"response":{"ok":{"found":false}}}),
            );
        }
        assert_eq!(step["ok"]["call"]["kind"], "commit");
        let reply = json!({"op":"resume","handle":id,"pending":step["ok"]["pending"],"response":{"error":code}});
        let out = call(reply.clone());
        assert!(out.get("ok").is_none());
        assert_eq!(out["error"]["code"], want);
        assert_eq!(
            out["error"]["message"]
                .as_str()
                .unwrap()
                .contains("commit outcome unknown"),
            code == "E_TIMEOUT"
        );
        assert_eq!(call(reply)["error"]["code"], "E_SDK");
    }
    assert_eq!(call(json!({"op":"close","handle":id})), json!({"ok":null}));
}

#[test]
fn pending_callbacks_and_reserved_runs_keep_their_original_version() {
    let root = std::env::temp_dir().join(format!("codel-ffi-reload-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    struct Fixture(std::path::PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _guard = Fixture(root.clone());
    let source = root.join("registry.yaml");
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/policies/parallel-table");
    for name in ["registry.yaml", "limits.yaml", "input-schema.yaml"] {
        std::fs::copy(fixture.join(name), root.join(name)).unwrap();
    }
    let live = call(json!({"op":"open","root":root,"host_provider":true}))["ok"].clone();
    let id = live["handle"].as_u64().unwrap();
    let start = call(json!({"op":"start","handle":id,"as_of":0,"facts":{"amount":1}}));
    let updated = std::fs::read_to_string(&source)
        .unwrap()
        .replace("outcome: REVIEW", "outcome: DECLINE");
    std::fs::write(&source, updated).unwrap();
    let reload = call(json!({"op":"reload","handle":id}));
    assert_ne!(
        reload["ok"].as_str().unwrap(),
        live["revision"].as_str().unwrap()
    );
    let answer = call(
        json!({"op":"resume","handle":id,"pending":start["ok"]["pending"],"responses":[
            {"error":"E_TIMEOUT"},{"ok":{"status":200,"body":{"monthly":20000}}}
        ]}),
    );
    assert_eq!(answer["ok"]["result"]["outcome"], "REVIEW");
    assert_eq!(call(json!({"op":"close","handle":id})), json!({"ok":null}));

    let simple = r#"codel: "0.1"
registry: [{when: "true", pipeline: p}]
pipeline:
  id: p
  name: Example
  decision:
    - default: true
      results: {outcome: PASS}
"#;
    std::fs::write(&source, simple).unwrap();
    let id = call(json!({"op":"open","root":root}))["ok"]["handle"]
        .as_u64()
        .unwrap();
    let run = call(json!({"op":"reserve_run","handle":id}))["ok"]
        .as_u64()
        .unwrap();
    std::fs::write(&source, simple.replace("PASS", "DECLINE")).unwrap();
    assert!(call(json!({"op":"reload","handle":id}))["ok"].is_string());
    let result = call(json!({"op":"start","handle":id,"run":run,"facts":{"amount":1},"as_of":0}));
    assert_eq!(result["ok"]["result"]["outcome"], "PASS");
    assert_eq!(
        call(json!({"op":"interrupt_run","handle":id,"run":run})),
        json!({"ok":null})
    );
    assert_eq!(
        call(json!({"op":"execute","handle":id,"facts":{"amount":1},"as_of":0}))["ok"]["outcome"],
        "DECLINE"
    );
    assert_eq!(call(json!({"op":"close","handle":id})), json!({"ok":null}));
}

#[test]
fn dual_key_envelopes_rejected_and_provider_busy_preserved() {
    let err = resume_answer(json!({"ok": 1, "error": "E_TIMEOUT"}), false).unwrap_err();
    assert_eq!(err.code, "E_SDK");
    let busy = resume_answer(json!({"error": "E_PROVIDER_BUSY"}), true)
        .unwrap()
        .unwrap_err();
    assert_eq!(busy.code, "E_PROVIDER_BUSY");
    let route = resume_answer(json!({"error": "E_STATE_ROUTE"}), true)
        .unwrap()
        .unwrap_err();
    assert_eq!(route.code, "E_STATE_ROUTE");
}
