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
        if v.is_f64() && v.as_f64() == Some(0.0) {
            return codel_lang::number(0.0);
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
    decode_at(src, "", None, None)
}

pub(super) type Spans = Vec<std::collections::BTreeMap<String, SourceSpan>>;
pub(super) fn decode_at(
    src: &str,
    name: &str,
    warnings: Option<&mut Vec<V>>,
    spans: Option<&mut Spans>,
) -> Result<Vec<V>> {
    let mut edits = Vec::new();
    let collect = warnings.is_some() && src.contains('\'');
    let docs = parse(src, collect.then_some(&mut edits), spans).map_err(|mut error| {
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
    edits: Option<&mut Vec<crate::quoting::Edit>>,
) -> Result<Vec<V>> {
    parse(src, edits, None)
}

// Count raw quoted text, including escapes. YAML folds multiline scalars,
// so use a point for a folded value when its end cannot be proven.
fn span(
    chars: &[char],
    document: usize,
    pos: yaml_rust2::scanner::Marker,
    style: TScalarStyle,
    raw: &str,
) -> SourceSpan {
    let start = pos.index().min(chars.len());
    if start == chars.len() {
        return SourceSpan {
            document,
            line: pos.line(),
            column: pos.col() + 1,
            end_line: pos.line(),
            end_column: pos.col() + 1,
        };
    }
    let mut width = 0;
    match style {
        TScalarStyle::SingleQuoted | TScalarStyle::DoubleQuoted => {
            let quote = chars[start];
            let mut i = start + 1;
            while let Some(&ch) = chars.get(i) {
                i += 1;
                if ch == '\\' && quote == '"'
                    || ch == '\'' && quote == '\'' && chars.get(i) == Some(&'\'')
                {
                    i += 1;
                } else if ch == quote {
                    width = i - start;
                    break;
                }
            }
        }
        TScalarStyle::Plain
            if raw
                .chars()
                .eq(chars[start..].iter().copied().take(raw.chars().count())) =>
        {
            width = raw.chars().count()
        }
        _ => (),
    }
    let mut end_line = pos.line();
    let mut end_column = pos.col() + 1;
    for ch in &chars[start..start + width] {
        if *ch == '\n' {
            end_line += 1;
            end_column = 1;
        } else {
            end_column += 1;
        }
    }
    SourceSpan {
        document,
        line: pos.line(),
        column: pos.col() + 1,
        end_line,
        end_column,
    }
}

fn parse(
    src: &str,
    mut edits: Option<&mut Vec<crate::quoting::Edit>>,
    mut spans: Option<&mut Spans>,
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
        if let Some(index) = spans.as_deref_mut() {
            if matches!(ev, Event::DocumentStart) {
                index.push(Default::default());
            }
            if let Event::Scalar(ref raw, style, 0, None) = ev {
                // Keep only value locations. Never expand an adversarially large
                // parent key into thousands of copies before schema validation.
                if !matches!(stack.last(), Some((V::Object(_), None))) {
                    let mut path = String::new();
                    for (container, key) in &stack {
                        path.push('/');
                        if let Some(k) = key {
                            if k.len() > 1024 {
                                path.clear();
                                break;
                            }
                            path.push_str(&k.replace('~', "~0").replace('/', "~1"));
                        } else if let V::Array(xs) = container {
                            path.push_str(&xs.len().to_string());
                        }
                        if path.len() > 2048 {
                            path.clear();
                            break;
                        }
                    }
                    if !path.is_empty() {
                        let document = docs.len();
                        if let Some(map) = index.get_mut(document) {
                            map.insert(path, span(&chars, document, pos, style, raw));
                        }
                    }
                }
            }
        }
        let plain_scalar = matches!(ev, Event::Scalar(_, TScalarStyle::Plain, 0, None));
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
                        } else if (guard || matches!(key, Some("where" | "expression" | "rows")))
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
                    if k == "<<" && plain_scalar {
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
    if path.ends_with("/aggregate/window") && Window::parse(e.instance()).is_err() {
        let mut error = bad("invalid window: use 10min for minutes, 3mo for months, {calendar: 3mo} or {type: CALENDAR, size: 3, unit: MONTH}");
        error.field = path;
        return Some(error);
    }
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
        let message = if k == "authoring" && path.contains("/lookup/where") {
            "lookup.where requires a scalar literal or a dotted fact path without array indices"
                .into()
        } else {
            format!("invalid {k} document at {path}")
        };
        let mut er = err(code, message).stage("validate");
        er.field = path;
        return Err(er);
    }
    Ok(())
}
// Draft 7 cannot bind cell positions to the two header lengths.
fn table_shape(table: &V) -> Result<()> {
    let inputs = items(&table["inputs"]).len();
    let outputs = items(&table["outputs"]);
    let width = inputs + outputs.len();
    let names: std::collections::BTreeSet<_> = outputs.iter().map(text).collect();
    for (name, _) in pairs(&table["default"]) {
        if name != "signal" && !names.contains(name.as_str()) {
            return Err(bad("default variable must appear in outputs")
                .at("", &format!("/table/default/{name}")));
        }
    }
    static SIGNALS: OnceLock<V> = OnceLock::new();
    let signals = SIGNALS.get_or_init(|| schema!("common")["definitions"]["signal"]["enum"].take());
    let signal = outputs
        .iter()
        .position(|name| name == "signal")
        .map(|j| inputs + j);
    let mut tested = vec![false; inputs];
    let mut bytes = 0;
    for (i, row) in items(&table["rows"]).iter().enumerate() {
        let cells = items(row);
        let path = format!("/table/rows/{i}");
        if cells.len() != width {
            return Err(bad(format!("expected {width} cells, got {}", cells.len())).at("", &path));
        }
        let mut conditional = false;
        for (j, cell) in cells[..inputs].iter().enumerate() {
            let value = text(cell);
            if value == "*" {
                continue;
            }
            if !["==", "!=", ">=", "<=", ">", "<"].iter().any(|op| {
                value
                    .strip_prefix(op)
                    .is_some_and(|rhs| !rhs.trim().is_empty())
            }) {
                return Err(bad("expected a comparison or *").at("", &format!("{path}/{j}")));
            }
            tested[j] = true;
            conditional = true;
            bytes += text(&table["inputs"][j]).len() + 1 + value.len();
        }
        if !conditional {
            return Err(bad("use default for an unconditional row").at("", &path));
        }
        if let Some(j) = signal {
            if !items(signals).contains(&cells[j]) {
                return Err(bad("invalid table signal").at("", &format!("{path}/{j}")));
            }
        }
        let values = &cells[inputs..];
        if values.iter().all(V::is_object) {
            return Err(bad("a row must return a signal or assign a variable").at("", &path));
        }
        // Bound copies of long output names as well as expanded comparisons.
        for (name, cell) in outputs.iter().zip(values) {
            if name != "signal" && !cell.is_object() {
                bytes += text(name).len();
            }
        }
        if bytes > 1 << 20 {
            return Err(err("E_IMPORT_LIMIT", "expanded table exceeds 1 MiB")
                .stage("validate")
                .at("", &path));
        }
    }
    if let Some(j) = tested.iter().position(|used| !used) {
        return Err(bad("unused table input").at("", &format!("/table/inputs/{j}")));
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
        for item in group {
            match kind.as_str() {
                "rule" => integer_at(item, "score")?,
                "pipeline" => {
                    if let Some(steps) = item.get_mut("step").and_then(V::as_array_mut) {
                        for step in steps {
                            integer_at(step, "hops")?;
                            if let Some(members) =
                                step.get_mut("parallel").and_then(V::as_array_mut)
                            {
                                for m in members {
                                    integer_at(m, "hops")?;
                                }
                            }
                        }
                    }
                }
                "feature" => integer_at(item, "percentile")?,
                _ => (),
            }
        }
    }
    Ok(())
}
pub fn validate(src: &str) -> Result<Vec<V>> {
    let mut spans = Vec::new();
    let docs = decode_at(src, "", None, Some(&mut spans))?;
    validate_documents(docs, &mut Default::default(), &spans)
}

pub(super) fn check_versions(docs: &[V], spans: &Spans) -> Result<()> {
    for (i, d) in docs.iter().enumerate() {
        if d.get("registry").is_some() != d.get("codel").is_some()
            || d.get("codel").is_some() && d["codel"] != "0.1"
        {
            let message = if d["codel"] == "0.2" {
                "historical language 0.2 requires migration to 0.1, including resource and input contracts. Do not just change the version"
            } else {
                "only a Registry declares codel: \"0.1\". Check the originating release before migration"
            };
            let mut e = err("E_INVALID_VERSION", message).stage("validate");
            e.field = "/codel".into();
            e.span = spans.get(i).and_then(|m| m.get("/codel")).copied();
            return Err(e);
        }
    }
    Ok(())
}

pub(super) fn validate_documents(
    mut docs: Vec<V>,
    expansion: &mut super::feature::Expansion,
    spans: &Spans,
) -> Result<Vec<V>> {
    check_versions(&docs, spans)?;
    let single = docs.len() == 1;
    for (i, d) in docs.iter_mut().enumerate() {
        if d.get("import").is_some() && i > 0 {
            return Err(err("E_INVALID_IMPORT", "imports only in first document").stage("validate"));
        }
        let header = d.get("import").is_some() && d.as_object().is_some_and(|m| m.len() == 1);
        if header && single {
            return Err(bad("empty import header file"));
        }
        check(if header { "import-header" } else { "authoring" }, d).map_err(|mut e| {
            e.span = spans.get(i).and_then(|m| m.get(&e.field)).copied();
            e
        })?;
        if let Some(table) = d.get("table") {
            table_shape(table)?;
        }
        super::feature::expand(d, expansion).map_err(|mut e| {
            e.span = spans.get(i).and_then(|m| m.get(&e.field)).copied();
            e
        })?;
        normalize_resources(d)?;
    }
    Ok(docs)
}
pub fn input(src: &str) -> Result<V> {
    input_with_warnings(src, None)
}
pub(super) fn input_with_warnings(src: &str, warnings: Option<&mut Vec<V>>) -> Result<V> {
    let mut spans = Vec::new();
    let mut ds = decode_at(src, "input-schema", warnings, Some(&mut spans))?;
    if ds.len() != 1 {
        return Err(bad("expected one input contract"));
    }
    let v = ds.remove(0);
    check("input", &v).map_err(|mut e| {
        e.span = spans.first().and_then(|m| m.get(&e.field)).copied();
        e
    })?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expression_selector_belongs_to_normalized_schema() {
        let source = json!({"feature":[{"id":"total","expression":"facts.n * 2"}]});
        check("authoring", &source).unwrap();
        assert!(normalized(&source).is_err());
        let expanded = validate(&source.to_string()).unwrap();
        normalized(&expanded[0]).unwrap();
        assert_eq!(expanded[0]["feature"][0]["type"], "EXPRESSION");
        assert_eq!(expanded[0]["feature"][0]["method"], "EXPRESSION");
    }

    #[test]
    fn lookup_indices_are_rejected_in_both_document_shapes() {
        for predicate in [
            json!("id == facts.ids[0]"),
            json!({"all":["id == facts.ids[0]"]}),
        ] {
            let doc = json!({"feature":[{"id":"f","from":"source","lookup":{"where":predicate}}]});
            assert_eq!(
                check("authoring", &doc).unwrap_err().code,
                "E_INVALID_STRUCTURE"
            );
        }
        let indexed = json!({"feature":[{"type":"LOOKUP","id":"f","from":"source","lookup":{"equals":{"id":"${facts.ids[0]}"}}}]});
        assert!(normalized(&indexed).is_err());
        let literal = json!({"feature":[{"id":"f","from":"source","lookup":{"where":"id == 'facts.ids[0]'"}}]});
        check("authoring", &literal).unwrap();
        normalized(&validate(&literal.to_string()).unwrap()[0]).unwrap();
    }

    #[test]
    fn lookup_schemas_allow_long_identifiers_and_preserve_field_omission() {
        let id = "a".repeat(64);
        let mut source = json!({"feature":[{"id":id,"from":"data","lookup":{"where":"id == 5"}}]});
        for field in [None, Some(json!(id)), Some(json!("score"))] {
            if let Some(name) = &field {
                source["feature"][0]["lookup"]["field"] = name.clone();
            }
            check("authoring", &source).unwrap();
            let mut resolved = validate(&source.to_string()).unwrap();
            normalized(&resolved[0]).unwrap();
            assert_eq!(
                resolved[0]["feature"][0]["lookup"].get("field"),
                field.as_ref()
            );
            for invalid in [json!(null), json!("bad.field"), json!("")] {
                let mut bad = source.clone();
                bad["feature"][0]["lookup"]["field"] = invalid.clone();
                resolved[0]["feature"][0]["lookup"]["field"] = invalid;
                assert!(check("authoring", &bad).is_err());
                assert!(normalized(&resolved[0]).is_err());
            }
        }
    }

    #[test]
    fn temporal_time_override_is_invalid_in_both_schemas() {
        let mut source = json!({"feature":[{"id":"elapsed","from":"events",
            "temporal":{"where":"id == 1","method":"TIME_SINCE","unit":"MINUTES"}}]});
        let mut resolved = validate(&source.to_string()).unwrap();
        normalized(&resolved[0]).unwrap();
        source["feature"][0]["temporal"]["on"] = json!("created_at");
        resolved[0]["feature"][0]["on"] = json!("created_at");
        assert!(check("authoring", &source).is_err());
        assert!(normalized(&resolved[0]).is_err());
    }
}
