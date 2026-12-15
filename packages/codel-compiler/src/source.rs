use codel_lang::*;
use std::sync::OnceLock;
use yaml_rust2::{
    parser::{Event, Parser},
    scanner::TScalarStyle,
};
fn bad(m: impl Into<String>) -> Error {
    err("E_INVALID_STRUCTURE", m).stage("validate")
}
fn scalar(s: String, style: TScalarStyle) -> Result<V> {
    if style != TScalarStyle::Plain {
        return Ok(V::String(s));
    }
    match s.as_str() {
        "true" => return Ok(json!(true)),
        "false" => return Ok(json!(false)),
        "null" => return Ok(V::Null),
        "" => return Err(bad("empty YAML node")),
        _ => (),
    }
    static NUM: OnceLock<regex::Regex> = OnceLock::new();
    if NUM
        .get_or_init(|| {
            regex::Regex::new(r"^-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?$").unwrap()
        })
        .is_match(&s)
    {
        let v: V = serde_json::from_str(&s).map_err(|_| bad("number out of range"))?;
        if v.is_f64() && !s.contains(['.', 'e', 'E']) {
            if s == "-0" {
                return Ok(json!(0));
            }
            return Err(bad("integer out of range"));
        }
        return Ok(v);
    }
    let digits = s.trim_start_matches('-');
    if (digits.starts_with('0') && digits.len() > 1 && digits.bytes().all(|b| b.is_ascii_digit()))
        || matches!(
            s.to_ascii_lowercase().as_str(),
            ".nan" | ".inf" | "+.inf" | "-.inf"
        )
    {
        return Err(bad("invalid numeric spelling"));
    }
    Ok(V::String(s))
}
pub fn decode(src: &str) -> Result<Vec<V>> {
    if src.len() > 1 << 20 {
        return Err(err("E_IMPORT_LIMIT", "source exceeds 1 MiB").stage("validate"));
    }
    if src.lines().any(|s| s.starts_with('%')) {
        return Err(bad("YAML directives forbidden"));
    }
    let mut parser = Parser::new_from_str(src);
    let mut docs = vec![];
    let mut stack: Vec<(V, Option<String>)> = vec![];
    let chars: Vec<char> = src.chars().collect();
    loop {
        let (ev, pos) = parser.next_token().map_err(|x| bad(x.to_string()))?;
        if stack.len() > 256 {
            return Err(bad("excessive YAML nesting"));
        }
        let node = match ev {
            Event::StreamEnd => break,
            Event::StreamStart | Event::DocumentStart | Event::DocumentEnd => continue,
            Event::MappingStart(0, None) => {
                stack.push((json!({}), None));
                continue;
            }
            Event::SequenceStart(0, None) => {
                stack.push((json!([]), None));
                continue;
            }
            Event::SequenceEnd | Event::MappingEnd => {
                stack.pop().ok_or_else(|| bad("unbalanced YAML"))?.0
            }
            Event::Scalar(s, style, 0, None) => {
                if s == "~" && style == TScalarStyle::Plain && chars.get(pos.index()) != Some(&'~')
                {
                    return Err(bad("empty YAML node"));
                }
                scalar(s, style)?
            }
            _ => return Err(bad("tags, aliases and anchors forbidden")),
        };
        match stack.last_mut() {
            None => docs.push(node),
            Some((V::Array(a), _)) => a.push(node),
            Some((V::Object(m), key)) => {
                if let Some(k) = key.take() {
                    if m.insert(k.clone(), node).is_some() {
                        return Err(bad(format!("duplicate key {k} at line {}", pos.line())));
                    }
                } else {
                    let k = node.as_str().ok_or_else(|| bad("string key required"))?;
                    if k == "<<" {
                        return Err(bad("merge key forbidden"));
                    }
                    *key = Some(k.into())
                }
            }
            _ => return Err(bad("bad collection")),
        }
    }
    if docs.is_empty() {
        return Err(bad("empty file"));
    }
    Ok(docs)
}
macro_rules! schema {
    ($name:literal) => {
        serde_json::from_str::<V>(include_str!(concat!("../schema/", $name, ".json"))).unwrap()
    };
}
fn localize(v: &mut V, name: &str) {
    match v {
        V::Object(m) => {
            if let Some(V::String(r)) = m.get_mut("$ref") {
                let (file, frag) = r.split_once('#').unwrap();
                let target = if file.is_empty() {
                    name
                } else {
                    file.trim_end_matches(".json")
                };
                *r = format!("#/definitions/{target}{frag}")
            } else {
                for x in m.values_mut() {
                    localize(x, name)
                }
            }
        }
        V::Array(a) => {
            for x in a {
                localize(x, name)
            }
        }
        _ => (),
    }
}
fn check(k: &str, v: &V) -> Result<()> {
    static VALIDATORS: OnceLock<std::collections::HashMap<&'static str, jsonschema::Validator>> =
        OnceLock::new();
    let vs=VALIDATORS.get_or_init(||{
 let mut defs=json!({"common":schema!("common"),"authoring":schema!("authoring"),"language":schema!("language"),"external":schema!("external"),"input":schema!("input"),"import-header":schema!("import-header")});
 for (k,x) in defs.as_object_mut().unwrap(){localize(x,k)}
 ["authoring","input","import-header","language"].into_iter().map(|key|{
 let s=json!({"definitions":defs,"$ref":format!("#/definitions/{key}")});
 (key,jsonschema::draft7::new(&s).expect("bundled schema"))}).collect()
 });
    if let Err(e) = vs[k].validate(v) {
        let path = e.instance_path().to_string();
        let code = if k == "import-header" || path.starts_with("/import") {
            "E_INVALID_IMPORT"
        } else if matches!(
            e.kind(),
            jsonschema::error::ValidationErrorKind::AdditionalProperties { .. }
        ) {
            "E_UNKNOWN_FIELD"
        } else {
            "E_INVALID_STRUCTURE"
        };
        let mut er = err(code, format!("invalid {k} document at {path}")).stage("validate");
        er.field = path;
        return Err(er);
    }
    Ok(())
}
// Draft 7 accepts integral JSON numbers written as 1.0. Canonicalize only
// schema-defined integer fields. User payloads and expressions retain their types.
fn normalize_integers(doc: &mut V) -> Result<()> {
    fn integer_at(object: &mut V, key: &str) -> Result<()> {
        if let Some(v) = object.get_mut(key).filter(|x| x.is_f64()) {
            let n = v.as_f64().unwrap();
            if n.fract() != 0.0 || n >= (u64::MAX as f64) || n < (i64::MIN as f64) {
                return Err(bad(format!("invalid integer: {key}")));
            }
            *v = if n < 0.0 {
                json!(n as i64)
            } else {
                json!(n as u64)
            };
        }
        Ok(())
    }
    for (kind, obj) in doc.as_object_mut().unwrap() {
        let group = match obj {
            V::Array(xs) => xs.as_mut_slice(),
            x => std::slice::from_mut(x),
        };
        for item in group {
            match kind.as_str() {
                "rule" => integer_at(item, "score")?,
                "graph" => integer_at(item, "hops")?,
                "lists" => {
                    integer_at(item, "cache_ttl")?;
                    integer_at(item, "reload_interval")?;
                }
                "features" => {
                    integer_at(item, "percentile")?;
                    if item["type"] == "TEMPORAL" {
                        integer_at(item, "fallback")?;
                    }
                }
                "service" => {
                    integer_at(item, "timeout_ms")?;
                    if let Some(ops) = item.get_mut("operations").and_then(V::as_object_mut) {
                        for op in ops.values_mut() {
                            integer_at(op, "timeout_ms")?;
                        }
                    }
                }
                "pipeline" => {
                    if let Some(steps) = item.get_mut("steps").and_then(V::as_array_mut) {
                        for step in steps {
                            integer_at(step, "timeout_ms")?;
                            if let Some(members) =
                                step.get_mut("parallel").and_then(V::as_array_mut)
                            {
                                for member in members {
                                    integer_at(member, "timeout_ms")?;
                                }
                            }
                        }
                    }
                }
                _ => (),
            }
        }
    }
    Ok(())
}
pub fn validate(src: &str) -> Result<Vec<V>> {
    let mut docs = decode(src)?;
    let single = docs.len() == 1;
    for (i, d) in docs.iter_mut().enumerate() {
        if d.get("registry").is_some() != d.get("codel").is_some()
            || d.get("codel").is_some() && d["codel"] != "0.1"
        {
            return Err(err(
                "E_INVALID_VERSION",
                "only a Registry declares codel: \"0.1\"",
            )
            .stage("validate"));
        }
        if d.get("import").is_some() && i > 0 {
            return Err(err("E_INVALID_IMPORT", "imports only in first document").stage("validate"));
        }
        let header = d.get("import").is_some() && d.as_object().is_some_and(|m| m.len() == 1);
        if header && single {
            return Err(bad("empty import header file"));
        }
        check(if header { "import-header" } else { "authoring" }, d)?;
        normalize_integers(d)?;
    }
    Ok(docs)
}
pub fn input(src: &str) -> Result<V> {
    let mut ds = decode(src)?;
    if ds.len() != 1 {
        return Err(bad("expected one input contract"));
    }
    let v = ds.remove(0);
    check("input", &v)?;
    fn walk(f: &V, depth: usize, count: &mut usize) -> Result<()> {
        for (_, field) in pairs(f) {
            *count += 1;
            if depth > 16 || *count > 1024 {
                return Err(bad("input contract exceeds limits"));
            }
            walk(&field["fields"], depth + 1, count)?
        }
        Ok(())
    }
    walk(&v["fields"], 1, &mut 0)?;
    Ok(v)
}
pub fn normalized(v: &V) -> Result<()> {
    check("language", v)
}
