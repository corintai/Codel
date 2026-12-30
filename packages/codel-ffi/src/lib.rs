//! Synchronous JSON ABI. Handles are process-local and never reused.
use codel::{err, Call, Engine, Record, Result, Snapshot, Value};
use serde_json::{json, value::RawValue};
use std::{
    collections::BTreeMap,
    ffi::{c_char, c_void, CStr, CString},
    sync::{Arc, LazyLock, Mutex},
};

#[derive(Clone)]
enum Handle {
    Fixed(Arc<Snapshot>),
    Live(Arc<Engine>),
}
impl Handle {
    fn snapshot(&self) -> Arc<Snapshot> {
        match self {
            Self::Fixed(snapshot) => snapshot.clone(),
            Self::Live(engine) => engine.snapshot(),
        }
    }
    fn register(self) -> Result<Value> {
        let snapshot = self.snapshot();
        let mut table = HANDLES.lock().map_err(|_| bad())?;
        let id = table.next.checked_add(1).ok_or_else(bad)?;
        table.next = id;
        table.policies.insert(id, self);
        Ok(json!({"handle":id,"revision":snapshot.revision(),"managed":snapshot.runtime.is_some()}))
    }
}
struct Run {
    owner: u32,
    flag: Arc<std::sync::atomic::AtomicBool>,
    snapshot: Arc<Snapshot>,
}
#[derive(Default)]
struct Handles {
    next: u32,
    policies: BTreeMap<u32, Handle>,
    next_token: u64,
    runs: BTreeMap<u64, Run>,
    pending: BTreeMap<u64, (u32, bool, codel::Continuation)>,
}
static HANDLES: LazyLock<Mutex<Handles>> = LazyLock::new(Default::default);
type Callback = extern "C" fn(usize, *const c_char, *mut c_void);
fn bad() -> codel::Error {
    err("E_SDK", "invalid SDK request or closed policy")
}
fn resume_answer(data: Value, commit: bool) -> Result<Result<Value>> {
    if !data.as_object().is_some_and(|m| {
        m.len() == 1
            && (m.contains_key("ok")
                || m.get("error")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty()))
    }) {
        return Err(bad());
    }
    Ok(answer(data, commit))
}

fn answer(mut data: Value, commit: bool) -> Result<Value> {
    if let Some(value) = data.get_mut("ok") {
        return Ok(value.take());
    }
    match data["error"].as_str() {
        Some("E_STATE_CONFLICT") if commit => Err(err("E_STATE_CONFLICT", "state conflict")),
        Some("E_STATE_ROUTE") if commit => {
            Err(err("E_STATE_ROUTE", "State writes span multiple providers"))
        }
        Some("E_PROVIDER_BUSY") => Err(err("E_PROVIDER_BUSY", "provider busy")),
        Some("E_FEATURE_FRESHNESS") => Err(err(
            "E_FEATURE_FRESHNESS",
            "cannot verify feature freshness",
        )),
        Some("E_TIMEOUT") => Err(err("E_TIMEOUT", "provider timeout")),
        Some("E_TRANSPORT") => Err(err("E_TRANSPORT", "transport failure")),
        Some("E_BINDING") => Err(err("E_BINDING", "provider not registered")),
        Some("E_AS_OF_UNAVAILABLE") => Err(err(
            "E_AS_OF_UNAVAILABLE",
            "historical snapshot unavailable",
        )),
        Some("E_EXECUTION_LIMIT") => Err(err("E_EXECUTION_LIMIT", "provider budget exhausted")),
        Some("E_LIST_UNAVAILABLE") => Err(err("E_LIST_UNAVAILABLE", "List unavailable")),
        _ => Err(err("E_PROVIDER", "provider failed")),
    }
}
fn emit(id: u32, step: codel::Progress) -> Result<Value> {
    match step {
        codel::Progress::Complete(record) => Ok(json!({"result":record.result?})),
        codel::Progress::Pending(call, next) => {
            let siblings = next.siblings();
            let mut table = HANDLES.lock().map_err(|_| bad())?;
            if !table.policies.contains_key(&id) {
                return Err(bad());
            }
            let token = table
                .next_token
                .checked_add(1)
                .filter(|v| *v < (1_u64 << 53))
                .ok_or_else(bad)?;
            table.next_token = token;
            table
                .pending
                .insert(token, (id, call.kind == "commit", next));
            drop(table);
            let mut out = json!({"pending":token,"call":call});
            if !siblings.is_empty() {
                out["siblings"] = json!(siblings)
            }
            Ok(out)
        }
    }
}
fn dispatch(
    mut req: Value,
    raw: &[u8],
    input: Option<&RawValue>,
    cb: Option<Callback>,
    context: usize,
) -> Result<Value> {
    let op = req["op"].as_str().ok_or_else(bad)?.to_owned();
    if op == "spec" {
        return Ok(codel::spec::FILES
            .iter()
            .map(|&(path, text)| (path.to_owned(), Value::from(text)))
            .collect::<serde_json::Map<_, _>>()
            .into());
    }
    if op == "capabilities" {
        return Ok(codel::capabilities());
    }
    if op == "validate" {
        return Ok(json!(codel::validate(
            req["source"].as_str().ok_or_else(bad)?
        )?
        .len()));
    }
    // A stale client must not silently open a policy without its configuration.
    if matches!(op.as_str(), "compile" | "open" | "check_sql_schema")
        && (req.get("bindings").is_some() || req.get("resources").is_some_and(Value::is_null))
    {
        return Err(err(
            "E_BINDING",
            "expected a path or configuration object in resources",
        ));
    }
    if op == "check_sql_schema" {
        let resources = match &req["resources"] {
            Value::String(path) => codel::ResourceConfig::from_file(path.as_ref())?,
            doc @ Value::Object(_) => codel::ResourceConfig::from_value(doc)?,
            _ => return Err(bad()),
        };
        let provider = match &req["provider_id"] {
            Value::Null => None,
            Value::String(id) => Some(id.as_str()),
            _ => return Err(bad()),
        };
        return resources.check_sql_schema(provider);
    }
    if matches!(op.as_str(), "compile" | "open") {
        let document = req
            .get_mut("resources")
            .filter(|v| v.is_object())
            .map(Value::take);
        let root = req["root"].as_str().ok_or_else(bad)?;
        let entry = req["entry"].as_str().unwrap_or("registry.yaml");
        let input = req["input"].as_str().unwrap_or("input-schema.yaml");
        let resources = req
            .get("resources")
            .filter(|v| !v.is_null())
            .map(|path| path.as_str().map(std::path::Path::new).ok_or_else(bad))
            .transpose()?;
        if req["host_provider"] == true && (resources.is_some() || document.is_some()) {
            return Err(err("E_BINDING", "choose resources or a callback"));
        }
        if op == "compile" && document.is_none() {
            let fixed = Snapshot::load_files(root.as_ref(), entry, input, resources)?;
            return Handle::Fixed(Arc::new(fixed)).register();
        }
        let reload: codel::ReloadConfig = match req.get("reload") {
            None => Default::default(),
            Some(value) => serde_json::from_value(value.clone())
                .map_err(|_| err("E_RELOAD_CONFIG", "invalid reload configuration"))?,
        };
        reload.validate()?;
        let engine = if let Some(document) = document {
            let engine = Engine::open_document(
                root.as_ref(),
                entry,
                input,
                document,
                std::path::Path::new("."),
            )?;
            if op == "compile" {
                return Handle::Fixed(engine.snapshot()).register();
            }
            engine
        } else if req["host_provider"] == true {
            Engine::open_for_provider(root.as_ref(), entry, input)?
        } else {
            Engine::open_files(root.as_ref(), entry, input, resources)?
        };
        let source = std::path::Path::new(root)
            .canonicalize()
            .map_err(|_| bad())?;
        return Handle::Live(Arc::new(engine.with_reload(reload, source)?)).register();
    }
    let id = u32::try_from(req["handle"].as_u64().ok_or_else(bad)?).map_err(|_| bad())?;
    let handle = {
        let mut table = HANDLES.lock().map_err(|_| bad())?;
        if op == "close" {
            let removed = table.policies.remove(&id);
            table.runs.retain(|_, run| {
                if run.owner == id {
                    run.flag.store(true, std::sync::atomic::Ordering::Release);
                }
                run.owner != id
            });
            table.pending.retain(|_, (owner, _, _)| *owner != id);
            drop(table);
            drop(removed);
            return Ok(Value::Null);
        }
        table.policies.get(&id).cloned().ok_or_else(bad)?
    };
    if op == "reload_status" {
        let Handle::Live(engine) = handle else {
            return Err(bad());
        };
        return Ok(json!(engine.reload_status()));
    }
    if op == "reload" {
        let Handle::Live(engine) = handle else {
            return Err(bad());
        };
        let loaded = engine.reload().map_err(|e| match e {
            codel::ReloadError::Busy => err("E_RELOAD_BUSY", "reload already in progress"),
            codel::ReloadError::Invalid(e) => e,
            codel::ReloadError::Stale => bad(),
        })?;
        return Ok(json!(loaded.revision()));
    }
    let (snapshot, run_flag) = match (op.as_str(), req.get("run")) {
        ("start", Some(token)) => {
            let table = HANDLES.lock().map_err(|_| bad())?;
            let run = table
                .runs
                .get(&token.as_u64().ok_or_else(bad)?)
                .filter(|run| run.owner == id)
                .ok_or_else(bad)?;
            (run.snapshot.clone(), Some(run.flag.clone()))
        }
        _ => (handle.snapshot(), None),
    };
    let policy = &snapshot.policy;
    let runtime = &snapshot.runtime;
    if op == "inspect" {
        let id = match req.get("resource") {
            None | Some(Value::Null) => None,
            Some(v) => Some(v.as_str().ok_or_else(bad)?),
        };
        // Use the same immutable snapshot for both the policy and its type information.
        let resolved = runtime
            .as_ref()
            .map(|rt| policy.with_catalog(&rt.catalog()))
            .transpose()?;
        let policy = resolved.as_ref().unwrap_or(policy);
        let mut result = policy.inspect(id)?;
        result["warnings"] = json!(policy.warnings());
        return Ok(result);
    }
    if op == "catalog" {
        let runtime = runtime
            .as_ref()
            .ok_or_else(|| err("E_BINDING", "catalog requires managed resources"))?;
        return Ok(json!(runtime.catalog()));
    }
    if op == "revision" {
        return Ok(json!(snapshot.revision()));
    }
    if op == "snapshot" {
        return Handle::Fixed(snapshot).register();
    }
    if matches!(op.as_str(), "reserve_run" | "interrupt_run") {
        if op == "reserve_run" && runtime.is_none() {
            return Err(bad());
        }
        let mut table = HANDLES.lock().map_err(|_| bad())?;
        if !table.policies.contains_key(&id) {
            return Err(bad());
        }
        if op == "reserve_run" {
            let token = table
                .next_token
                .checked_add(1)
                .filter(|v| *v < (1_u64 << 53))
                .ok_or_else(bad)?;
            table.next_token = token;
            table.runs.insert(
                token,
                Run {
                    owner: id,
                    flag: Arc::default(),
                    snapshot,
                },
            );
            return Ok(json!(token));
        }
        let token = req["run"].as_u64().ok_or_else(bad)?;
        if table.runs.get(&token).is_some_and(|r| r.owner == id) {
            let run = table.runs.remove(&token).ok_or_else(bad)?;
            run.flag.store(true, std::sync::atomic::Ordering::Release);
        }
        return Ok(Value::Null);
    }
    if matches!(op.as_str(), "resume" | "cancel") {
        let token = req["pending"].as_u64().ok_or_else(bad)?;
        let mut table = HANDLES.lock().map_err(|_| bad())?;
        if !table.pending.get(&token).is_some_and(|item| item.0 == id) {
            return Err(bad());
        }
        let (_, commit, next) = table.pending.remove(&token).ok_or_else(bad)?;
        drop(table);
        if op == "cancel" {
            return Ok(Value::Null);
        }
        if req.get("response").is_some() == req.get("responses").is_some() {
            return Err(bad());
        }
        if let Some(responses) = req.get_mut("responses") {
            let Value::Array(data) = responses.take() else {
                return Err(bad());
            };
            return emit(
                id,
                next.resume_batch(
                    data.into_iter()
                        .map(|v| resume_answer(v, commit))
                        .collect::<Result<_>>()?,
                )?,
            );
        }
        return emit(
            id,
            next.resume(resume_answer(req["response"].take(), commit)?),
        );
    }
    if matches!(
        op.as_str(),
        "dispatch" | "recover_actions" | "action_status" | "abandon_action"
    ) {
        if cb.is_some() {
            return Err(bad());
        }
        let journal = std::path::Path::new(req["journal"].as_str().ok_or_else(bad)?);
        let identity = |field: &str| {
            req.get(field)
                .filter(|v| !v.is_null())
                .map(|v| v.as_str().ok_or_else(bad))
                .transpose()
        };
        let request_id = identity("request_id")?;
        let execution_id = identity("execution_id")?;
        if execution_id.is_some() && (request_id.is_some() || op == "dispatch") {
            return Err(bad());
        }
        let key = request_id.or(execution_id);
        if op == "abandon_action" {
            return codel::Runtime::abandon_action(journal, key.ok_or_else(bad)?);
        }
        if op == "action_status" {
            return codel::Runtime::action_status(journal, key);
        }
        let rt = runtime
            .as_ref()
            .ok_or_else(|| err("E_BINDING", "Action delivery requires managed resources"))?;
        if op == "recover_actions" {
            return rt.recover_actions(journal, key.ok_or_else(bad)?);
        }
        let as_of = req["as_of"].as_i64().ok_or_else(bad)?;
        return policy.dispatch(
            policy.parse_facts(input.ok_or_else(bad)?.get().as_bytes())?,
            as_of,
            rt,
            request_id,
            journal,
        );
    }
    if op == "check_catalog" {
        let catalog = codel::ResourceCatalog::try_from(req["catalog"].take())?;
        policy.check_catalog(&catalog)?;
        return Ok(json!(catalog.revision()));
    }
    if matches!(op.as_str(), "replay" | "simulate") {
        let bound;
        let policy = if let Some(catalog) = req.get_mut("catalog").filter(|c| !c.is_null()) {
            bound = policy.with_catalog(&codel::ResourceCatalog::try_from(catalog.take())?)?;
            &bound
        } else {
            policy
        };
        let record = req["record"].take();
        let (tape, bytes, path): (Record, &[u8], &[&str]) = match &record {
            Value::String(text) => (
                codel::strict_json(text.as_bytes()).map_err(|_| bad())?,
                text.as_bytes(),
                &["facts"],
            ),
            _ => (
                serde_json::from_value(record).map_err(|_| bad())?,
                raw,
                &["record", "facts"],
            ),
        };
        if op == "replay" {
            policy.check_record_numbers(bytes, path, &tape)?;
        } else {
            policy.check_request_numbers(bytes, path)?;
        }
        return if op == "simulate" {
            policy.simulate_record(&tape)?.result
        } else {
            policy.replay(&tape)?.result
        };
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
        let data = reply.ok_or_else(|| err("E_PROVIDER", "missing provider reply"))?;
        resume_answer(data, call.kind == "commit")?
    };
    let callback = codel::OrderedProvider(provider);
    let provider: &dyn codel::Provider = match runtime.as_ref() {
        Some(_) if cb.is_some() => return Err(err("E_BINDING", "choose resources or a callback")),
        Some(runtime) => runtime,
        None => &callback,
    };
    let input = input.ok_or_else(bad)?.get();
    if op == "execute_batch" {
        let rows: Vec<&RawValue> = serde_json::from_str(input).map_err(|_| bad())?;
        let mut batch = Vec::with_capacity(rows.len());
        for (index, row) in rows.into_iter().enumerate() {
            match policy.parse_facts(row.get().as_bytes()) {
                Ok(value) => batch.push(value),
                Err(mut error) => {
                    // A lexical rejection is a row error. Preserve earlier commits
                    // and give any earlier evaluation failure precedence.
                    if !batch.is_empty() {
                        policy.execute_batch(batch, as_of, provider)?;
                    }
                    error.message = format!("batch[{index}] {}", error.message);
                    return Err(error);
                }
            }
        }
        return policy
            .execute_batch(batch, as_of, provider)
            .map(Value::Array);
    }
    let input = input.as_bytes();
    let facts = match policy.parse_facts(input) {
        Ok(value) => value,
        Err(_) if matches!(op.as_str(), "record" | "record_json" | "record_detailed") => {
            let tape = policy
                .rejected_input_with_trace(input, as_of, op != "record_detailed")?
                .into();
            return record_response(&op, &req, tape, codel::ExecutionDetails::empty());
        }
        Err(e) => return Err(e),
    };
    match op.as_str() {
        "start" if runtime.is_some() => {
            struct Guarded<'a, P: codel::Provider> {
                inner: &'a P,
                flag: Option<&'a std::sync::atomic::AtomicBool>,
            }
            impl<P: codel::Provider> codel::Provider for Guarded<'_, P> {
                fn call(&self, c: &Call) -> Result<Value> {
                    if self
                        .flag
                        .is_some_and(|f| f.load(std::sync::atomic::Ordering::Acquire))
                    {
                        return Err(err("E_EXECUTION_LIMIT", "request cancelled"));
                    }
                    self.inner.call(c)
                }
                fn prepare_call(&self, c: &Call) -> Result<()> {
                    self.inner.prepare_call(c)
                }
                fn validate_action(&self, to: &str, intent: &Value) -> Result<()> {
                    self.inner.validate_action(to, intent)
                }
            }
            let rt = runtime.as_ref().ok_or_else(bad)?;
            let ms = req["timeout_ms"].as_u64().unwrap_or(30000).min(30000);
            let until = std::time::Instant::now() + std::time::Duration::from_millis(ms);
            let request = rt.evaluation(std::time::SystemTime::now(), until, None);
            let guarded = Guarded {
                inner: &request,
                flag: run_flag.as_deref(),
            };
            Ok(json!({"result":policy.execute(facts,as_of,&guarded)?}))
        }
        "start" => emit(id, policy.start(facts, as_of, Default::default(), false)),
        "execute" => policy.execute(facts, as_of, provider),
        "execute_response" if req["trace"] != true => {
            if req.get("trace").is_some_and(|v| !v.is_boolean()) {
                return Err(bad());
            }
            policy.execute_response(facts, as_of, provider)
        }
        "record_detailed" | "execute_response" => {
            let execution = (op == "execute_response")
                .then(codel::Execution::new)
                .transpose()?;
            let (mut record, details) = match runtime.as_ref() {
                Some(rt) => {
                    let proofs = codel::Proofs::default();
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
                    let (record, details) = policy.record_detailed(
                        facts,
                        as_of,
                        &rt.evaluation(std::time::SystemTime::now(), deadline, Some(&proofs)),
                    );
                    (
                        rt.attach_evidence(record, proofs.into_inner().map_err(|_| bad())?),
                        details,
                    )
                }
                None => {
                    let (record, details) = policy.record_detailed(facts, as_of, provider);
                    (record.into(), details)
                }
            };
            policy.retain_record_numbers(&mut record.record, input)?;
            if let Some(execution) = execution {
                return policy.decision_response(execution, &record.record, details);
            }
            record_response(&op, &req, record, details)
        }
        "record" | "record_json" => {
            let mut tape = match runtime.as_ref() {
                Some(rt) => policy.record_runtime(facts, as_of, rt),
                None => policy.record(facts, as_of, provider).into(),
            };
            policy.retain_record_numbers(&mut tape.record, input)?;
            record_response(&op, &req, tape, Default::default())
        }
        _ => Err(bad()),
    }
}

fn record_response(
    op: &str,
    req: &Value,
    record: codel::RuntimeRecord,
    details: codel::ExecutionDetails,
) -> Result<Value> {
    let tape = if op == "record_json" || (op == "record_detailed" && req["raw"] == true) {
        Value::String(serde_json::to_string(&record).map_err(|_| bad())?)
    } else {
        json!(record)
    };
    if op != "record_detailed" {
        return Ok(tape);
    }
    Ok(json!({"record": tape, "details": {
        "pipeline": details.pipeline, "features": details.features,
        "summary": details.summary, "truncated": details.truncated
    }}))
}
/// # Safety
/// Use the supplied sink only within its callback. Response must be valid NUL-terminated UTF-8 JSON.
#[no_mangle]
pub unsafe extern "C" fn codel_reply(sink: *mut c_void, response: *const c_char) {
    if !sink.is_null() && !response.is_null() {
        *sink.cast::<Option<Value>>() =
            codel::strict_json(CStr::from_ptr(response).to_bytes()).ok();
    }
}

// Validate the whole wire format, including duplicate keys, before
// dispatch. Delay only request numbers until the handle and operation
// have been checked and the correct input contract is known.
fn decode_request(raw: &[u8]) -> Result<(Value, Option<Box<RawValue>>)> {
    let mut fields: BTreeMap<String, Box<RawValue>> = codel::strict_json(raw).map_err(|_| bad())?;
    let op: String =
        serde_json::from_str(fields.get("op").ok_or_else(bad)?.get()).map_err(|_| bad())?;
    let facts = if matches!(
        op.as_str(),
        "execute_batch"
            | "execute"
            | "execute_response"
            | "record"
            | "record_json"
            | "record_detailed"
            | "dispatch"
            | "start"
    ) {
        let input = fields.remove("facts").ok_or_else(bad)?;
        // Validate the envelope before decoding any request numbers.
        let start = if op == "execute_batch" { '[' } else { '{' };
        if !input.get().starts_with(start) {
            return Err(bad());
        }
        Some(input)
    } else {
        None
    };
    Ok((serde_json::to_value(fields).map_err(|_| bad())?, facts))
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
        let raw = CStr::from_ptr(request).to_bytes();
        let (req, input) = decode_request(raw)?;
        dispatch(req, raw, input.as_deref(), cb, context)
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pending_tokens_are_owned_single_use_and_released_by_close() {
        let invoke = |v: Value| {
            let raw = serde_json::to_vec(&v).unwrap();
            let (req, input) = decode_request(&raw)?;
            dispatch(req, &raw, input.as_deref(), None, 0)
        };
        let root = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/policies/case-review"
        );
        let load = || invoke(json!({"op":"compile","root":root})).unwrap()["handle"].clone();
        let owner = load();
        let other = load();
        let begin = || {
            let facts: Value =
                serde_json::from_str(include_str!("../../../tests/bindings/request.json")).unwrap();
            invoke(json!({"op":"start","handle":owner,"facts":facts,"as_of":0})).unwrap()
        };
        let step = begin();
        let token = &step["pending"];
        assert_eq!(step["call"]["kind"], "state");
        assert!(invoke(json!({"op":"cancel","handle":other,"pending":token})).is_err());
        let reply =
            json!({"op":"resume","handle":owner,"pending":token,"response":{"ok":{"found":false}}});
        let next = invoke(reply.clone()).unwrap();
        assert!(invoke(reply).is_err());
        let cancel = json!({"op":"cancel","handle":owner,"pending":next["pending"]});
        invoke(cancel.clone()).unwrap();
        assert!(invoke(cancel).is_err());
        let left = begin()["pending"].as_u64().unwrap();
        for handle in [owner, other] {
            invoke(json!({"op":"close","handle":handle})).unwrap();
        }
        assert!(!HANDLES.lock().unwrap().pending.contains_key(&left));
    }
}

#[cfg(test)]
mod abi_tests;
