//! Synchronous JSON ABI. Handles are process-local and never reused.
use codel::{err, Call, Policy, Record, Result, Value};
use serde_json::json;
use std::{
    collections::BTreeMap,
    ffi::{c_char, c_void, CStr, CString},
    sync::{LazyLock, Mutex},
};

#[derive(Default)]
struct Handles {
    next: u32,
    policies: BTreeMap<u32, Policy>,
}
static HANDLES: LazyLock<Mutex<Handles>> = LazyLock::new(Default::default);
type Callback = extern "C" fn(usize, *const c_char, *mut c_void);
fn bad() -> codel::Error {
    err("E_SDK", "invalid SDK request or closed policy")
}
fn dispatch(mut req: Value, cb: Option<Callback>, context: usize) -> Result<Value> {
    let op = req["op"].as_str().ok_or_else(bad)?.to_owned();
    if op == "validate" {
        return Ok(json!(codel::validate(
            req["source"].as_str().ok_or_else(bad)?
        )?
        .len()));
    }
    if op == "compile" {
        let root = req["root"].as_str().ok_or_else(bad)?;
        let p = Policy::load(
            root.as_ref(),
            req["entry"].as_str().unwrap_or("registry.yaml"),
            req["input"].as_str().unwrap_or("input-schema.yaml"),
        )?;
        let mut table = HANDLES.lock().map_err(|_| bad())?;
        let id = table.next.checked_add(1).ok_or_else(bad)?;
        table.next = id;
        let reply = json!({"handle":id,"revision":p.revision()});
        table.policies.insert(id, p);
        return Ok(reply);
    }
    let id = u32::try_from(req["handle"].as_u64().ok_or_else(bad)?).map_err(|_| bad())?;
    let policy = {
        let mut table = HANDLES.lock().map_err(|_| bad())?;
        if op == "close" {
            table.policies.remove(&id);
            return Ok(Value::Null);
        }
        table.policies.get(&id).cloned().ok_or_else(bad)?
    };
    if op == "replay" {
        let tape: Record = match req["record"].take() {
            Value::String(raw) => serde_json::from_str(&raw).map_err(|_| bad())?,
            value => serde_json::from_value(value).map_err(|_| bad())?,
        };
        return policy.replay(&tape)?.result;
    }
    let as_of = req["as_of"].as_i64().ok_or_else(bad)?;
    let provider = |call: &Call| {
        let invoke = cb.ok_or_else(|| err("E_BINDING", "provider not registered"))?;
        let input = CString::new(json!(call).to_string()).map_err(|_| bad())?;
        let mut reply: Option<Value> = None;
        invoke(
            context,
            input.as_ptr(),
            std::ptr::from_mut(&mut reply).cast(),
        );
        let mut data = reply.ok_or_else(|| err("E_PROVIDER", "missing provider reply"))?;
        if let Some(v) = data.get_mut("ok") {
            return Ok(v.take());
        }
        if call.kind == "commit" && data["error"] == "E_STATE_CONFLICT" {
            return Err(err("E_STATE_CONFLICT", "state conflict"));
        }
        Err(err("E_PROVIDER", "provider failed"))
    };
    let facts = req["facts"].take();
    match op.as_str() {
        "execute_batch" => {
            let Value::Array(batch) = facts else {
                return Err(bad());
            };
            policy
                .execute_batch(batch, as_of, &provider)
                .map(Value::Array)
        }
        "execute" => policy.execute(facts, as_of, &provider),
        "record" => Ok(json!(policy.record(facts, as_of, &provider))),
        "record_json" => serde_json::to_string(&policy.record(facts, as_of, &provider))
            .map(Value::String)
            .map_err(|_| bad()),
        _ => Err(bad()),
    }
}
/// # Safety
/// Use the supplied sink only within its callback. Response must be valid NUL-terminated UTF-8 JSON.
#[no_mangle]
pub unsafe extern "C" fn codel_reply(sink: *mut c_void, response: *const c_char) {
    if !sink.is_null() && !response.is_null() {
        *sink.cast::<Option<Value>>() =
            serde_json::from_slice(CStr::from_ptr(response).to_bytes()).ok();
    }
}
/// # Safety
/// Request must be NUL-terminated and callback must obey codel.h. Release the returned pointer once.
#[no_mangle]
pub unsafe extern "C" fn codel_invoke(
    request: *const c_char,
    cb: Option<Callback>,
    context: usize,
) -> *mut c_char {
    let response = std::panic::catch_unwind(|| {
        if request.is_null() {
            return Err(bad());
        }
        let req = serde_json::from_slice(CStr::from_ptr(request).to_bytes()).map_err(|_| bad())?;
        dispatch(req, cb, context)
    })
    .unwrap_or_else(|_| Err(err("E_SDK", "SDK failure")));
    let wire = match response {
        Ok(v) => json!({"ok":v}),
        Err(e) => json!({"error":e}),
    };
    CString::new(wire.to_string())
        .expect("escaped JSON")
        .into_raw()
}
/// # Safety
/// Only free a live pointer returned by codel_invoke, at most once.
#[no_mangle]
pub unsafe extern "C" fn codel_free(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(CString::from_raw(ptr))
    }
}
