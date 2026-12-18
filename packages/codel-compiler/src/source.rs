use codel_lang::*;
use std::sync::OnceLock;
use yaml_rust2::{
    parser::{Event, Parser},
    scanner::{Scanner, TScalarStyle, TokenType},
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
        if !matches_type(&v, "INTEGER") && !s.contains(['.', 'e', 'E']) {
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
    decode_at(src, "", None)
}

pub(super) fn decode_at(src: &str, name: &str, warnings: Option<&mut Vec<V>>) -> Result<Vec<V>> {
    let mut edits = Vec::new();
    let collect = warnings.is_some() && src.contains('\'');
    let docs = decode_raw(src, collect.then_some(&mut edits)).map_err(|mut error| {
        if error.code == "E_INVALID_STRUCTURE" {
            if let Some((_, first)) = crate::quoting::recovery(src) {
                error.message.push_str(". ");
                error.message.push_str(&first.hint());
            }
        }
        error
    })?;
    if let Some(out) = warnings {
        out.extend(edits.iter().map(|edit| edit.warning(name)));
    }
    Ok(docs)
}

pub(super) fn decode_raw(
    src: &str,
    mut edits: Option<&mut Vec<crate::quoting::Edit>>,
) -> Result<Vec<V>> {
    if src.len() > 1 << 20 {
        return Err(err("E_IMPORT_LIMIT", "source exceeds 1 MiB").stage("validate"));
    }
    // Only a directive token is forbidden. A quoted continuation may also start with '%'.
    if (src.starts_with('%')
        || src.contains("\n%")
        || src.contains("\r%")
        || src.starts_with("\u{feff}%"))
        && Scanner::new(src.chars()).any(|t| {
            matches!(
                t.1,
                TokenType::VersionDirective(..) | TokenType::TagDirective(..)
            )
        })
    {
        return Err(bad("YAML directives forbidden"));
    }
    let mut parser = Parser::new_from_str(src);
    let mut docs = vec![];
    let mut stack: Vec<(V, Option<String>)> = vec![];
    let chars: Vec<char> = src.chars().collect();
    let mut bytes = src.char_indices().enumerate().peekable();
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
                let value = matches!(
                    stack.last(),
                    Some((V::Array(_), _)) | Some((V::Object(_), Some(_)))
                );
                if (value && style == TScalarStyle::SingleQuoted && edits.is_some())
                    || (style == TScalarStyle::Plain && s.contains(['\'', '"', '(']))
                {
                    while bytes.peek().is_some_and(|(i, _)| *i < pos.index()) {
                        bytes.next();
                    }
                    if let Some(&(_, (byte, _))) = bytes.peek() {
                        let key = stack.iter().rev().find_map(|(_, k)| k.as_deref());
                        let guard = matches!(key, Some("when" | "all" | "any" | "not"));
                        if style == TScalarStyle::SingleQuoted {
                            if let (Some(out), Some(edit)) = (
                                edits.as_mut(),
                                crate::quoting::single_quoted(
                                    src,
                                    &s,
                                    pos.line(),
                                    pos.col(),
                                    byte,
                                    guard,
                                ),
                            ) {
                                out.push(edit);
                            }
                        } else if (guard
                            || matches!(key, Some("where" | "expression" | "conditions")))
                            && crate::quoting::split_expression(src, &s, byte)
                        {
                            return Err(bad(format!(
                                "YAML punctuation interrupts an expression at line {}",
                                pos.line()
                            )));
                        }
                    }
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
// oneOf wraps errors from grouped resources and step selectors. Walk the
// failed branches only for diagnostics tied to a specific language construct.
fn language_error(e: &jsonschema::ValidationError<'_>) -> Option<Error> {
    use jsonschema::error::ValidationErrorKind as Kind;
    let mut path = e.instance_path().to_string();
    let schema = e.schema_path().as_str();
    let (code, message) = match e.kind() {
        Kind::OneOfNotValid { context } | Kind::AnyOf { context } => {
            return context.iter().flatten().find_map(language_error)
        }
        Kind::AdditionalProperties { unexpected } if schema.contains("/condition/") => {
            let key = unexpected.first()?.replace('~', "~0").replace('/', "~1");
            path.push('/');
            path.push_str(&key);
            ("E_UNKNOWN_FIELD", "unknown condition group operator")
        }
        Kind::Not { .. } if schema.contains("/condition/") && e.instance().is_string() => {
            ("E_INVALID_EXPRESSION", "use a bare condition")
        }
        Kind::Pattern { .. }
            if [
                "/valueString/",
                "/expressionValue/",
                "/factString/",
                "/lookupColumn/",
            ]
            .iter()
            .any(|part| schema.contains(part)) =>
        {
            let s = e.instance().as_str()?;
            if template(s).is_ok_and(|parts| {
                !parts
                    .iter()
                    .any(|x| matches!(x, Part::Expr(expr) if expr.is_empty()))
            }) {
                return None;
            }
            ("E_INVALID_EXPRESSION", "invalid substitution")
        }
        _ => return None,
    };
    let mut error = err(code, message).stage("validate");
    error.field = path;
    Some(error)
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
        if let Some(error) = language_error(&e) {
            return Err(error);
        }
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
fn normalize_resources(doc: &mut V) -> Result<()> {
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
        for (index, item) in group.iter_mut().enumerate() {
            match kind.as_str() {
                "rule" => integer_at(item, "score")?,
                "graph" => integer_at(item, "hops")?,
                "feature" => {
                    integer_at(item, "percentile")?;
                    if item["type"] == "TEMPORAL" {
                        integer_at(item, "fallback")?;
                    }
                }
                "service" => {
                    let service_id = text(&item["id"]).to_owned();
                    if let Some(ops) = item.get_mut("operation").and_then(V::as_array_mut) {
                        let mut ids = std::collections::BTreeSet::new();
                        for (op_index, op) in ops.iter_mut().enumerate() {
                            let id = text(&op["id"]);
                            if !ids.insert(id.to_owned()) {
                                return Err(err(
                                    "E_DUPLICATE_ID",
                                    format!("duplicate operation {service_id}.{id}"),
                                )
                                .stage("validate")
                                .at("", &format!("/service/{index}/operation/{op_index}/id")));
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
    validate_documents(decode(src)?, &mut Default::default())
}

pub(super) fn check_versions(docs: &[V]) -> Result<()> {
    for d in docs {
        if d.get("registry").is_some() != d.get("codel").is_some()
            || d.get("codel").is_some() && d["codel"] != "0.1"
        {
            return Err(err(
                "E_INVALID_VERSION",
                "only a Registry declares codel: \"0.1\"",
            )
            .stage("validate"));
        }
    }
    Ok(())
}

pub(super) fn validate_documents(
    mut docs: Vec<V>,
    expansion: &mut super::feature::Expansion,
) -> Result<Vec<V>> {
    check_versions(&docs)?;
    let single = docs.len() == 1;
    for (i, d) in docs.iter_mut().enumerate() {
        if d.get("import").is_some() && i > 0 {
            return Err(err("E_INVALID_IMPORT", "imports only in first document").stage("validate"));
        }
        let header = d.get("import").is_some() && d.as_object().is_some_and(|m| m.len() == 1);
        if header && single {
            return Err(bad("empty import header file"));
        }
        check(if header { "import-header" } else { "authoring" }, d)?;
        super::feature::expand(d, expansion)?;
        normalize_resources(d)?;
    }
    Ok(docs)
}
pub fn input(src: &str) -> Result<V> {
    input_with_warnings(src, None)
}
pub(super) fn input_with_warnings(src: &str, warnings: Option<&mut Vec<V>>) -> Result<V> {
    let mut ds = decode_at(src, "input-schema", warnings)?;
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
