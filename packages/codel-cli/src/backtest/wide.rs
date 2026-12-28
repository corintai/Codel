//! A wide CSV is a scenario, not a recording. Preserve exact input bytes
//! for replay and spool only one decoded row at a time for evaluation.
use super::{output_error, Context};
use codel::{backtest::EventPlan, err, Result, Value};
use csv::StringRecord;
use serde::Serialize;
use serde_json::value::{to_raw_value, RawValue};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

pub(super) const NAME: &str = "samples.csv";

pub(super) fn detected(path: &Path) -> bool {
    path.extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("csv"))
}

struct Input {
    file: File,
    archive: Option<File>,
    hash: Sha256,
    write_failed: bool,
    quote: Quote,
    line: usize,
    cr: bool,
    starts: VecDeque<(usize, Vec<usize>)>,
    column: usize,
    bad_line: Option<usize>,
}

// csv accepts unterminated fields, which can silently swallow later samples.
// Check quoting across read boundaries, including escaped quotes and CRLF.
#[derive(Clone, Copy)]
enum Quote {
    RecordStart,
    Start,
    Plain,
    Inside,
    Closed,
}

impl Input {
    fn check_quotes(&mut self, bytes: &[u8]) {
        use Quote::*;
        for &b in bytes {
            // csv positions can point at the LF of the preceding CRLF.
            // Keep actual record starts only for the reader's buffered bytes.
            if matches!(self.quote, RecordStart) && !matches!(b, b'\r' | b'\n') {
                self.column = 0;
                self.starts.push_back((self.line, Vec::new()));
                self.quote = Start;
            }
            self.quote = match (self.quote, b) {
                (Inside, b'"') => Closed,
                (Start, b'"') => {
                    // StringRecord alone cannot distinguish an omitted cell from "".
                    if let Some((_, quoted)) = self.starts.back_mut() {
                        quoted.push(self.column);
                    }
                    Inside
                }
                (Inside, _) | (Closed, b'"') => Inside,
                (_, b',') => {
                    self.column += 1;
                    Start
                }
                (_, b'\r' | b'\n') => RecordStart,
                (Plain, b'"') | (Closed, _) => {
                    self.bad_line.get_or_insert(self.line);
                    return;
                }
                _ => Plain,
            };
            self.line += usize::from(b == b'\r' || (b == b'\n' && !self.cr));
            self.cr = b == b'\r';
        }
    }
}

impl Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read(buf)?;
        let bytes = &buf[..n];
        if self.line == 0 {
            self.line = 1;
            self.check_quotes(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes));
        } else {
            self.check_quotes(bytes);
        }
        if n == 0 && matches!(self.quote, Quote::Inside) {
            self.bad_line.get_or_insert(self.line);
        }
        self.hash.update(&buf[..n]);
        if let Some(file) = &mut self.archive {
            file.write_all(&buf[..n])
                .inspect_err(|_| self.write_failed = true)?;
        }
        Ok(n)
    }
}

enum Column {
    Id,
    Time,
    Fact(String, String, Option<String>),
    Resource(String, Vec<String>),
}

// IDs may contain dots. Only a unique split supported by the policies
// and their known fields is safe, even for columns with no populated cells.
fn resource_column(
    plan: &EventPlan<'_>,
    kind: &str,
    rest: &str,
) -> std::result::Result<Column, &'static str> {
    let mut found = None;
    for (id, _) in plan
        .baseline
        .into_iter()
        .chain([plan.candidate])
        .flat_map(|p| p.resources(kind))
    {
        let Some(suffix) = rest.strip_prefix(id) else {
            continue;
        };
        let path: Vec<_> = if suffix.is_empty() {
            vec![]
        } else if let Some(fields) = suffix.strip_prefix('.') {
            fields.split('.').take(65).map(String::from).collect()
        } else {
            continue;
        };
        if path.len() > 64 || path.iter().any(String::is_empty) {
            continue;
        }
        let valid = match kind {
            "feature" | "list" => path.is_empty(),
            "model" => path.len() == 1,
            "service" => !path.is_empty(),
            "graph" => {
                path.is_empty() || matches!(path.as_slice(), [k] if k == "count" || k == "complete")
            }
            _ => false,
        };
        if valid && plan.accepts_sample_column(kind, id, &path) {
            if found.as_ref().is_some_and(|(other, _)| other != &id) {
                return Err("ambiguous CSV resource column, multiple resource IDs match");
            }
            found = Some((id, path));
        }
    }
    found
        .map(|(id, path)| Column::Resource(format!("{kind}.{id}"), path))
        .ok_or("unknown resource or invalid CSV response field")
}

fn columns(
    header: &StringRecord,
    plan: &EventPlan<'_>,
    column: &mut usize,
) -> std::result::Result<Vec<Column>, &'static str> {
    let mut names = BTreeSet::new();
    let mut facts = BTreeSet::new();
    let mut columns = Vec::new();
    for (i, name) in header.iter().enumerate() {
        *column = i + 1;
        if name.trim().is_empty() || name != name.trim() || !names.insert(name) {
            return Err("invalid CSV header");
        }
        let col = match name {
            "id" => Column::Id,
            "as_of" => Column::Time,
            _ => {
                let (prefix, rest) = name.split_once('.').unwrap_or((name, ""));
                if matches!(prefix, "feature" | "list" | "model" | "service" | "graph") {
                    resource_column(plan, prefix, rest)?
                } else {
                    let field = name.strip_prefix("facts.").unwrap_or(name);
                    if field.is_empty() || field.contains('.') || !facts.insert(field) {
                        return Err("invalid CSV header");
                    }
                    let original = plan.baseline.unwrap_or(plan.candidate).input_contract()
                        ["fields"][field]["type"]
                        .as_str();
                    let candidate =
                        plan.candidate.input_contract()["fields"][field]["type"].as_str();
                    // Decode the archived bytes independently on schema changes.
                    let base_ty = original.unwrap_or("STRING");
                    let new_ty = candidate.unwrap_or("STRING");
                    Column::Fact(
                        field.into(),
                        base_ty.into(),
                        (new_ty != base_ty).then(|| new_ty.into()),
                    )
                }
            }
        };
        columns.push(col);
    }
    *column = 0;
    // Reject a scalar and its subfields only within the same resource.
    let resources: BTreeSet<_> = columns
        .iter()
        .filter_map(|col| match col {
            Column::Resource(key, path) => Some((key, path)),
            _ => None,
        })
        .collect();
    if !names.contains("id")
        || !names.contains("as_of")
        || resources
            .iter()
            .zip(resources.iter().skip(1))
            .any(|((a, parent), (b, child))| a == b && child.starts_with(parent))
    {
        return Err("invalid CSV header");
    }
    Ok(columns)
}

// Keep numeric tokens until both policies have checked the original digits.
// Invalid scalar types remain strings for the normal per-side schema errors.
fn fact(ty: &str, cell: &str) -> Option<Box<RawValue>> {
    let raw = cell.trim();
    let literal = match ty {
        "NUMBER" | "INTEGER" => matches!(raw.as_bytes().first(), Some(b'-' | b'0'..=b'9')),
        "BOOLEAN" => {
            return match raw.to_ascii_lowercase().as_str() {
                "true" => to_raw_value(&true).ok(),
                "false" => to_raw_value(&false).ok(),
                _ => to_raw_value(cell).ok(),
            }
        }
        "OBJECT" | "ARRAY" if raw.starts_with(['{', '[']) => {
            // Never decode an ambiguous object. Preserve invalid text so the
            // side expecting a structured value gets a row-level schema error.
            codel_lang::check_unique_json(raw.as_bytes()).is_ok()
        }
        _ => false,
    };
    if literal {
        if let Ok(value) = serde_json::from_str::<&RawValue>(raw) {
            return Some(value.to_owned());
        }
    }
    to_raw_value(cell).ok()
}

// Check bare integers before serde can round a token larger than u64 to f64.
// The caller has already checked JSON syntax, nesting depth and key uniqueness.
fn safe_integers(raw: &RawValue) -> bool {
    let token = raw.get();
    match token.as_bytes()[0] {
        b'{' => serde_json::from_str::<BTreeMap<String, &RawValue>>(token)
            .is_ok_and(|o| o.into_values().all(safe_integers)),
        b'[' => serde_json::from_str::<Vec<&RawValue>>(token)
            .is_ok_and(|a| a.into_iter().all(safe_integers)),
        b'-' | b'0'..=b'9' if !token.contains(['.', 'e', 'E']) => token
            .parse::<i64>()
            .is_ok_and(|i| i.unsigned_abs() <= codel_lang::MAX_INT as u64),
        _ => true,
    }
}

fn resource(cell: &str) -> Option<Value> {
    let raw = cell.trim();
    if raw == "null" {
        return Some(Value::Null);
    }
    if raw.eq_ignore_ascii_case("true") || raw.eq_ignore_ascii_case("false") {
        return Some(Value::Bool(raw.eq_ignore_ascii_case("true")));
    }
    if raw.starts_with(['{', '[', '"']) {
        let value = codel::strict_json(raw.as_bytes()).ok()?;
        return safe_integers(serde_json::from_str(raw).ok()?).then_some(value);
    }
    if matches!(raw.as_bytes().first(), Some(b'-' | b'0'..=b'9')) {
        if let Ok(token) = serde_json::from_str::<&RawValue>(raw) {
            if !safe_integers(token) {
                return None;
            }
            return serde_json::from_str(raw).ok();
        }
    }
    Some(Value::String(cell.into()))
}

#[derive(Serialize)]
struct Row<'a> {
    schema_version: u32,
    kind: &'static str,
    id: &'a str,
    as_of: i64,
    facts: BTreeMap<&'a str, Box<RawValue>>,
    observations: [(); 0],
}

#[derive(Serialize)]
struct Extra<'a> {
    responses: BTreeMap<&'a str, Value>,
    candidate_facts: Option<BTreeMap<&'a str, Box<RawValue>>>,
}

#[derive(serde::Deserialize)]
pub(super) struct Frozen {
    pub responses: BTreeMap<String, Value>,
    pub candidate_facts: Option<Box<RawValue>>,
}

fn decode<'a>(
    columns: &'a [Column],
    record: &'a StringRecord,
    quoted: &[usize],
    column: &mut usize,
) -> Option<(Row<'a>, Extra<'a>)> {
    let (mut id, mut time) = (None, None);
    let mut facts = BTreeMap::new();
    let mut responses = BTreeMap::new();
    let mut overrides = BTreeMap::new();
    for (i, (col, cell)) in columns.iter().zip(record).enumerate() {
        *column = i + 1;
        match col {
            Column::Id if cell.trim().is_empty() => return None,
            Column::Id => id = Some(cell),
            Column::Time => time = Some(cell.parse::<i64>().ok()?),
            Column::Resource(_, _) if cell.is_empty() => continue,
            Column::Fact(name, ty, candidate) => {
                let present = |ty: &str| {
                    !cell.is_empty() || (ty == "STRING" && quoted.binary_search(&i).is_ok())
                };
                if present(ty) {
                    facts.insert(name.as_str(), fact(ty, cell)?);
                }
                if let Some(new_ty) = candidate {
                    let value = if present(new_ty) {
                        Some(fact(new_ty, cell)?)
                    } else {
                        None
                    };
                    overrides.insert(name.as_str(), value);
                }
            }
            Column::Resource(key, path) => {
                let mut target = responses.entry(key.as_str()).or_insert(Value::Null);
                for field in path {
                    target = &mut target[field.as_str()];
                }
                let value = resource(cell)?;
                if key.starts_with("graph.") && path.is_empty() && !value.is_number() {
                    return None;
                }
                *target = value;
            }
        }
    }
    let candidate_facts = (!overrides.is_empty()).then(|| {
        let mut candidate = facts.clone();
        for (name, value) in overrides {
            match value {
                Some(v) => {
                    candidate.insert(name, v);
                }
                None => {
                    candidate.remove(name);
                }
            }
        }
        candidate
    });
    let id = id?;
    Some((
        Row {
            schema_version: super::SCHEMA_VERSION,
            kind: "event",
            id,
            as_of: time?,
            facts,
            observations: [],
        },
        Extra {
            responses,
            candidate_facts,
        },
    ))
}

pub(super) fn scan(
    ctx: &Context,
    path: &Path,
    archive: Option<&Path>,
    plan: &EventPlan<'_>,
    mut visit: impl FnMut(&[u8], Option<&[u8]>) -> Result<()>,
) -> Result<(usize, String)> {
    let invalid = |line: usize| {
        err("E_DATASET", "invalid CSV sample")
            .stage("validate")
            .at(&path.to_string_lossy(), &line.to_string())
    };
    let input = Input {
        file: File::open(path).map_err(|_| invalid(0))?,
        archive: archive
            .map(|dir| File::create_new(dir.join(NAME)))
            .transpose()
            .map_err(output_error)?,
        hash: Sha256::new(),
        write_failed: false,
        quote: Quote::RecordStart,
        line: 0,
        cr: false,
        starts: VecDeque::new(),
        column: 0,
        bad_line: None,
    };
    let mut reader = csv::Reader::from_reader(input);
    let failure = |r: &csv::Reader<Input>, n| {
        if r.get_ref().write_failed {
            output_error(())
        } else {
            invalid(n)
        }
    };
    let header = reader.headers().cloned().map_err(|_| failure(&reader, 1))?;
    let (header_line, _) = reader.get_mut().starts.pop_front().unwrap_or_default();
    let issue = |line, column, reason: &str| {
        let mut e = invalid(line);
        e.message = reason.to_owned();
        e.span = Some(codel_lang::SourceSpan {
            line,
            column,
            ..Default::default()
        });
        e
    };
    let mut column = 0;
    let columns =
        columns(&header, plan, &mut column).map_err(|reason| issue(header_line, column, reason))?;
    let mut count = 0;
    let mut record = StringRecord::new();
    loop {
        ctx.check("validate")?;
        let result = reader.read_record(&mut record);
        let (line, quoted) = reader
            .get_mut()
            .starts
            .pop_front()
            .unwrap_or((count + 2, Vec::new()));
        let more = result.map_err(|_| failure(&reader, line))?;
        if let Some(line) = reader.get_ref().bad_line {
            return Err(invalid(line));
        }
        if !more {
            break;
        }
        let (row, replies) = decode(&columns, &record, &quoted, &mut column)
            .ok_or_else(|| issue(line, column, "invalid CSV cell"))?;
        for (key, value) in &replies.responses {
            plan.validate_sample_response(key, value).map_err(|err| {
                let first = columns
                    .iter()
                    .position(|col| matches!(col,Column::Resource(k,path) if k == key && (err.field.is_empty() || path.first()==Some(&err.field))))
                    .unwrap_or_default();
                issue(
                    line,
                    first + 1,
                    "invalid resource response starting at this column",
                )
            })?;
        }
        let raw = serde_json::to_vec(&row).map_err(|_| invalid(line))?;
        let extra = serde_json::to_vec(&replies).map_err(|_| invalid(line))?;
        visit(&raw, Some(&extra)).map_err(|e| {
            if e.code == "E_DATASET" {
                invalid(line)
            } else {
                e
            }
        })?;
        count += 1;
        if count % 1024 == 0 {
            ctx.progress("validate", count, None);
        }
    }
    if count == 0 {
        return Err(invalid(2));
    }
    let input = reader.into_inner();
    if let Some(file) = input.archive {
        file.sync_all().map_err(output_error)?;
    }
    Ok((count, format!("{:x}", input.hash.finalize())))
}
