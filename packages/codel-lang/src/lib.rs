//! Codel 0.1 expression tree, compiled data and diagnostics.
use serde::{Deserialize, Serialize};
pub use serde_json::{json, Value as V};
use std::collections::{BTreeMap, BTreeSet};
pub mod expression;
pub mod request;
pub use expression::*;
pub type Result<T> = std::result::Result<T, Error>;
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Error {
    pub operation: String,
    pub code: String,
    pub message: String,
    #[serde(flatten)]
    pub location: Box<Location>,
}

/// Original YAML document and half-open character range. Lines and columns start at 1.
#[derive(Debug, Copy, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SourceSpan {
    pub document: usize,
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Location {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub span: Option<SourceSpan>,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub source: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub field: String,
}
impl std::ops::Deref for Error {
    type Target = Location;
    fn deref(&self) -> &Location {
        &self.location
    }
}
impl std::ops::DerefMut for Error {
    fn deref_mut(&mut self) -> &mut Location {
        &mut self.location
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} {} {}{} {}",
            self.operation, self.code, self.source, self.field, self.message
        )
    }
}
impl std::error::Error for Error {}
pub fn err(code: &str, msg: impl Into<String>) -> Error {
    Error {
        operation: "compile".into(),
        code: code.into(),
        message: msg.into(),
        location: Box::default(),
    }
}
impl Error {
    pub fn stage(mut self, s: &str) -> Self {
        self.operation = s.into();
        self
    }
    /// Keep caller context separate from the location of the failing expression.
    pub fn via(mut self, caller: &str) -> Self {
        self.message = format!("{caller} -> {}", self.message);
        self
    }
    pub fn at(mut self, s: &str, p: &str) -> Self {
        if self.source.is_empty() {
            self.source = s.into();
            self.field = p.into()
        }
        self
    }
}
pub const MAX_INT: i64 = 9007199254740991;
pub fn integer(n: i128) -> Result<V> {
    if n.unsigned_abs() > MAX_INT as u128 {
        Err(err("E_NUMBER_OVERFLOW", "integer exceeds exact range"))
    } else {
        Ok(json!(n as i64))
    }
}
pub fn number(n: f64) -> Result<V> {
    let n = if n == 0.0 { 0.0 } else { n };
    serde_json::Number::from_f64(n)
        .map(V::Number)
        .ok_or_else(|| err("E_NUMBER_OVERFLOW", "nonfinite number"))
}
/// Non-null Feature result type. A source-dependent type stays unknown until binding.
pub fn aggregate_type(method: &str, input: &str) -> &'static str {
    match method {
        "COUNT" | "DISTINCT" | "TIME_SINCE" => "INTEGER",
        "AVG" | "STDDEV" | "MEDIAN" | "PERCENTILE" => "NUMBER",
        "MIN" | "MAX" | "SUM" if input == "INTEGER" => "INTEGER",
        "MIN" | "MAX" | "SUM" if input == "NUMBER" => "NUMBER",
        _ => "?",
    }
}
pub fn scalar_type(x: &V) -> &'static str {
    match x {
        V::Null => "null",
        V::Bool(_) => "BOOLEAN",
        V::String(_) => "STRING",
        V::Object(_) => "OBJECT",
        V::Array(_) => "ARRAY",
        V::Number(n) if n.is_f64() => "NUMBER",
        _ => "INTEGER",
    }
}
pub fn matches_type(x: &V, t: &str) -> bool {
    (scalar_type(x) == t || (t == "NUMBER" && x.is_number()))
        && (!x.is_number()
            || x.is_f64()
            || x.as_i64()
                .is_some_and(|i| i.unsigned_abs() <= MAX_INT as u64))
}
/// The step schema requires exactly one selector. Routes have no resource ID.
pub fn step_kind(step: &V) -> Result<&'static str> {
    let mut selectors = [
        "rule", "ruleset", "table", "parallel", "pipeline", "service", "model", "graph", "state",
        "route",
    ]
    .into_iter()
    .filter(|key| step.get(*key).is_some());
    match (selectors.next(), selectors.next()) {
        (Some("route"), None) => Ok("router"),
        (Some(key), None) => Ok(key),
        _ => Err(err("E_INVALID_STRUCTURE", "expected one step selector")),
    }
}
/// Split the schema-validated Service selector into a binding and operation key.
pub fn service_target(step: &V) -> Result<(&str, &str)> {
    text(&step["service"])
        .rsplit_once('.')
        .filter(|(id, op)| !id.is_empty() && !op.is_empty() && !op.contains('.'))
        .ok_or_else(|| err("E_INVALID_STRUCTURE", "expected service: name.operation"))
}
/// Resolve the field for a named Lookup result and its recorded call.
/// Keep omission visible in the declaration: scalar sources forbid an explicit field.
pub fn lookup_field<'a>(id: &'a str, lookup: &'a V) -> &'a str {
    lookup.get("field").map_or(id, text)
}
pub fn text(v: &V) -> &str {
    v.as_str().unwrap_or_default()
}
pub fn items(v: &V) -> &[V] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
pub fn pairs(v: &V) -> impl Iterator<Item = (&String, &V)> {
    v.as_object().into_iter().flatten()
}
pub type Resources = BTreeMap<String, BTreeMap<String, V>>;
/// Validated local graph. Offsets index the original, immutable steps array.
#[derive(Debug, Clone, Default)]
pub struct StepPlan {
    pub offsets: BTreeMap<String, usize>,
    pub order: Vec<usize>,
}
impl StepPlan {
    pub fn entry<'a>(&self, rows: &'a [V]) -> &'a str {
        self.order.first().map_or("end", |&i| text(&rows[i]["id"]))
    }
}
/// Logical row query. Physical tables, SQL dialects and request values are
/// resolved separately, so a compiled policy can run with different bindings.
#[derive(Debug, Clone)]
pub struct FeatureQuery {
    pub entity: String,
    pub dimension: String,
    pub window_seconds: Option<i64>,
    pub method: String,
    pub field: Option<String>,
    pub predicates: Vec<RowPredicate>,
}

impl FeatureQuery {
    /// Resolve an alternate access key without changing the observation's
    /// declared dimension or its positional predicate operands.
    pub fn access_predicate(&self, allowed: impl Fn(&str) -> bool) -> Option<usize> {
        if allowed(&self.dimension) {
            return None;
        }
        self.predicates
            .iter()
            .position(|p| p.equality_column().is_some_and(&allowed))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RowPredicate {
    pub path: Vec<String>,
    pub op: Operator,
    pub operand: Expression,
}

impl RowPredicate {
    pub fn equality_column(&self) -> Option<&str> {
        if self.op == Operator::Eq
            && self.path.len() == 1
            && !matches!(&self.operand, Expression::Literal(v) if v.is_null() || v.is_array())
        {
            Some(&self.path[0])
        } else {
            None
        }
    }
}

pub type FieldTypes = BTreeMap<String, String>;
pub type OperationTypes = BTreeMap<(String, String), FieldTypes>;

/// Execution constraints inferred from source and refined by a Catalog.
/// Kept separate from declarations, which are part of recorded calls.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExecutionTypes {
    pub variables: FieldTypes,
    pub states: FieldTypes,
    pub params: OperationTypes,
    pub responses: OperationTypes,
    pub lists: FieldTypes,
    pub string_lookups: BTreeSet<String>,
}

pub type StepScopes = BTreeMap<String, BTreeMap<String, BTreeSet<String>>>;

#[derive(Debug, Clone, Default)]
pub struct Program {
    /// Document numbers are zero-based indices in the original YAML stream.
    pub documents: BTreeMap<(String, String), usize>,
    pub source_maps: BTreeMap<String, std::sync::Arc<Vec<BTreeMap<String, SourceSpan>>>>,
    /// Additional paths proven available before each step guard on every
    /// incoming call path. Required input fields remain in the input schema.
    pub step_scopes: StepScopes,
    pub nullable_features: BTreeSet<String>,
    pub feature_types: BTreeMap<String, String>,
    pub types: ExecutionTypes,
    pub language: String,
    pub input_digest: String,
    /// Non-blocking authoring diagnostics, separate from executable predicates.
    pub warnings: Vec<V>,
    /// Exact offline Catalog applied to this program, separate from the source revision.
    pub catalog_revision: Option<String>,
    /// Effective journal declarations for live calls whose wire request uses
    /// the original source declaration. Contains no provider configuration.
    pub runtime_declarations: Resources,
    /// Logical bindings from a resolved Catalog, independent of policy declarations.
    pub source_timestamps: BTreeMap<String, String>,
    pub source_publications: BTreeMap<String, String>,
    /// Types of dimension, filter and time columns consumed by each query.
    pub row_types: BTreeMap<String, FieldTypes>,
    pub access_predicates: BTreeMap<String, usize>,
    /// Catalog field type selected by a Lookup or aggregate, including offline providers.
    pub feature_inputs: BTreeMap<String, String>,
    pub queries: BTreeMap<String, std::sync::Arc<FeatureQuery>>,
    pub resources: Resources,
    pub origins: BTreeMap<(String, String), String>,
    /// Original paths of declarations lowered from collections or groups.
    pub source_paths: BTreeMap<(String, String), String>,
    pub registry: V,
    pub input: V,
    pub revision: String,
    pub expressions: BTreeMap<String, Expression>,
    pub templates: BTreeMap<String, Vec<Part>>,
    pub patterns: BTreeMap<String, regex::Regex>,
    pub table_rows: BTreeMap<String, Vec<V>>,
    pub steps: BTreeMap<String, StepPlan>,
    /// Stable postorder, including the target itself.
    pub dependencies: BTreeMap<String, Vec<String>>,
}
impl Program {
    /// External references in compiled expressions and executable steps.
    /// A declared but unused data source does not force a host binding.
    pub fn requirements(&self) -> BTreeMap<(String, String), bool> {
        use Expression::*;
        let mut refs = BTreeMap::new();
        let mut queue: Vec<_> = self.expressions.values().collect();
        while let Some(expr) = queue.pop() {
            match expr {
                FieldAccess(path) if path.len() >= 2 => {
                    let kind = path[0].as_str();
                    if matches!(kind, "feature" | "list" | "state") {
                        let id = if kind == "list" {
                            path[1..].join(".")
                        } else {
                            path[1].clone()
                        };
                        refs.insert((kind.to_string(), id), false);
                    }
                }
                Binary(a, _, b) => {
                    queue.push(a);
                    queue.push(b);
                }
                Unary(_, a) => queue.push(a),
                Call(_, args) => queue.extend(args),
                _ => {}
            }
        }
        for deps in self.dependencies.values() {
            for id in deps {
                refs.insert(("feature".into(), id.clone()), false);
            }
        }
        for (_, p) in self.all("pipeline") {
            for step in items(&p["step"])
                .iter()
                .flat_map(|s| std::iter::once(s).chain(items(&s["parallel"])))
            {
                if let Some(id) = step["state"].as_str() {
                    refs.insert(("state".into(), id.into()), true);
                } else if let Some(id) = step["model"].as_str() {
                    refs.insert(("model".into(), id.into()), false);
                } else if let Some(id) = step["graph"].as_str() {
                    refs.insert(("graph".into(), id.into()), false);
                } else if step.get("service").is_some() {
                    let (name, _) = service_target(step).expect("compiled Service selector");
                    refs.insert(("service".into(), name.into()), false);
                }
            }
        }
        refs
    }

    /// Query identity for a request evaluated against a frozen Catalog.
    pub fn bind_query_args(&self, id: &str, source: &str, args: &mut V) {
        if let Some(ts) = self.source_timestamps.get(source) {
            args["timestamp"] = json!(ts);
            if let Some(input) = self.feature_inputs.get(id) {
                args["input_type"] = json!(input);
            }
        }
    }

    /// Look up a raw source path relative to a declaration, including grouped Features.
    pub fn source_span(&self, kind: &str, id: &str, suffix: &str) -> Option<&SourceSpan> {
        let key = (kind.to_owned(), id.to_owned());
        let source = self.origins.get(&key)?;
        let map = self
            .source_maps
            .get(source)?
            .get(*self.documents.get(&key)?)?;
        let root = self
            .source_paths
            .get(&key)
            .cloned()
            .unwrap_or_else(|| format!("/{kind}"));
        map.get(&format!("{root}{suffix}")).or_else(|| {
            if suffix.is_empty() {
                map.get(&format!("{root}/id"))
            } else {
                None
            }
        })
    }

    pub fn locate_source(&self, error: Error, kind: &str, id: &str, suffix: &str) -> Error {
        if !error.source.is_empty() {
            return error;
        }
        let mut e = self.locate(error, kind, id, suffix);
        e.span = self.source_span(kind, id, suffix).copied();
        e
    }
    pub fn locate(&self, error: Error, kind: &str, id: &str, suffix: &str) -> Error {
        let key = (kind.to_owned(), id.to_owned());
        let Some(source) = self.origins.get(&key) else {
            return error;
        };
        let path = match self.source_paths.get(&key) {
            Some(base) => format!("{base}{suffix}"),
            None => format!("/{kind}{suffix}"),
        };
        error.at(source, &path)
    }
    pub fn get(&self, k: &str, id: &str) -> Result<&V> {
        self.resources
            .get(k)
            .and_then(|v| v.get(id))
            .ok_or_else(|| err("E_UNRESOLVED_REFERENCE", format!("unknown {k} {id}")))
    }
    pub fn external_calls(&self) -> impl Iterator<Item = (&V, bool)> {
        self.all("pipeline")
            .flat_map(|(_, p)| items(&p["step"]))
            .flat_map(|s| {
                std::iter::once((s, false)).chain(items(&s["parallel"]).iter().map(|m| (m, true)))
            })
            .filter(|(s, _)| matches!(step_kind(s), Ok("service" | "model" | "graph")))
    }
    pub fn service_calls(&self) -> impl Iterator<Item = (&V, bool)> {
        self.external_calls()
            .filter(|(s, _)| s.get("service").is_some())
    }
    pub fn all(&self, k: &str) -> impl Iterator<Item = (&String, &V)> {
        self.resources.get(k).into_iter().flatten()
    }
}
pub fn compile_regex(s: &str) -> Result<regex::Regex> {
    if s.len() > 4096 {
        return Err(err("E_INVALID_REGEX", "pattern exceeds 4096 bytes"));
    }
    regex::RegexBuilder::new(s)
        .nest_limit(64)
        .build()
        .map_err(|_| err("E_INVALID_REGEX", "invalid pattern"))
}
#[derive(Debug, Clone)]
pub enum Part {
    Literal(String),
    Expr(String),
}
pub fn template(s: &str) -> Result<Vec<Part>> {
    let mut parts = vec![];
    let mut lit = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '$' && chars.peek() == Some(&'$') && chars.clone().nth(1) == Some('{') {
            chars.next();
            chars.next();
            lit.push_str("${");
            continue;
        }
        if c != '$' || chars.peek() != Some(&'{') {
            lit.push(c);
            continue;
        }
        chars.next();
        if !lit.is_empty() {
            parts.push(Part::Literal(std::mem::take(&mut lit)))
        }
        let mut buf = String::new();
        let mut quote = None;
        loop {
            let c = chars
                .next()
                .ok_or_else(|| err("E_INVALID_EXPRESSION", "unclosed substitution"))?;
            if let Some(q) = quote {
                if c == '\\' {
                    buf.push(c);
                    buf.push(
                        chars
                            .next()
                            .ok_or_else(|| err("E_INVALID_EXPRESSION", "invalid escape"))?,
                    );
                    continue;
                }
                if c == q {
                    quote = None
                }
            } else if matches!(c, '\'' | '"') {
                quote = Some(c)
            } else if c == '}' {
                break;
            } else if c == '{' {
                return Err(err("E_INVALID_EXPRESSION", "nested expression"));
            }
            buf.push(c)
        }
        parts.push(Part::Expr(buf.trim().to_owned()));
    }
    if !lit.is_empty() || parts.is_empty() {
        parts.push(Part::Literal(lit))
    }
    Ok(parts)
}

pub fn filters(v: &V) -> &[V] {
    let w = &v["when"];
    if w.is_string() {
        std::slice::from_ref(w)
    } else {
        items(&w["all"])
    }
}
pub fn window_seconds(s: &str) -> Result<i64> {
    let s = s.strip_prefix("last_").unwrap_or(s);
    let (n, u) = s.split_at(s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len()));
    let mult = match u {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86400,
        "w" => 604800,
        "mo" => 2592000,
        _ => 0,
    };
    n.parse::<i64>()
        .ok()
        .and_then(|i| i.checked_mul(mult))
        .filter(|x| *x > 0)
        .ok_or_else(|| err("E_INVALID_STRUCTURE", "invalid time window"))
}

mod strict_json;
pub use strict_json::{check_unique_json, strict_json, strict_json_rows};
