//! One-line YAML conflicts. The compiler only diagnoses them. Formatting
//! runs the same checks before resolving imports and never guesses at comments.
use crate::source::decode_raw;
use codel_lang::{json, ExpressionParser, V};
use std::ops::Range;
use yaml_rust2::{
    parser::{Event, Parser},
    scanner::TScalarStyle,
};

#[derive(Debug)]
pub(crate) struct Edit {
    pub line: usize,
    pub column: usize,
    range: Range<usize>,
    replacement: String,
}

impl Edit {
    pub fn warning(&self, source: &str) -> V {
        json!({"code":"prefer_double_quotes","source":source,
            "line":self.line,"column":self.column,
            "message":"Use YAML double quotes around this string to protect special characters.",
            "suggestion":self.replacement})
    }
    pub fn hint(&self) -> String {
        format!("YAML punctuation conflicts with a string at line {}, column {}. Wrap the whole value in double quotes or run codel fmt.", self.line,self.column)
    }
}

fn special(s: &str) -> bool {
    matches!(s, "-" | "?")
        || s.starts_with([
            '@', '`', '%', '*', '&', '!', '|', '>', '#', '[', ']', '{', '}', ',',
        ])
        || ["- ", "? ", ": "].iter().any(|p| s.starts_with(p))
        || s.contains(": ")
        || s.contains(" #")
        || s.ends_with(':')
}

fn replace(src: &str, changes: &[Edit]) -> String {
    let mut out = String::with_capacity(src.len());
    let mut from = 0;
    for edit in changes {
        out.push_str(&src[from..edit.range.start]);
        out.push_str(&edit.replacement);
        from = edit.range.end;
    }
    out.push_str(&src[from..]);
    out
}

// Supply the exact original byte range even with Unicode before the scalar.
pub(crate) fn single_quoted(
    src: &str,
    value: &str,
    line: usize,
    col: usize,
    byte: usize,
    guard: bool,
) -> Option<Edit> {
    if !special(value)
        || value.contains(['\r', '\n'])
        || guard && value.starts_with('!') && crate::structured_condition(value).is_some()
    {
        return None;
    }
    let old = format!("'{}'", value.replace('\'', "''"));
    src.get(byte..)?.starts_with(&old).then(|| Edit {
        line,
        column: col + 1,
        range: byte..byte + old.len(),
        replacement: json!(value).to_string(),
    })
}

// Scan one Codel expression or text value up to the YAML comment or flow
// separator. Commas in calls, array literals and substitutions belong to it.
fn end(s: &str, flow: bool) -> usize {
    let mut quote = None;
    let mut depth = 0usize;
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '#' if i == 0 || s.as_bytes()[i - 1].is_ascii_whitespace() => return i,
            '"' | '\'' if i == 0 || !s.as_bytes()[i - 1].is_ascii_alphanumeric() => quote = Some(c),
            '(' | '[' | '{' => depth += 1,
            ',' | ']' | '}' if flow && depth == 0 => return i,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    s.len()
}

pub(crate) fn split_expression(src: &str, value: &str, byte: usize) -> bool {
    let Some(rest) = src[byte..].strip_prefix(value) else {
        return false;
    };
    let rest = rest.trim_start_matches([' ', '\t']);
    let flow = rest.starts_with(',');
    if !(flow || rest.starts_with('#') || rest.starts_with(": "))
        || ExpressionParser::parse(value).is_ok()
    {
        return false;
    }
    let Some(line) = src[byte..].lines().next() else {
        return false;
    };
    let full = line[..end(line, flow)].trim_end();
    full != value && ExpressionParser::parse(full).is_ok()
}

fn needs_quotes(key: &str, value: &str, flow: bool) -> bool {
    if value.is_empty() || matches!(value, ">" | "|" | ">-" | "|-" | ">+" | "|+") {
        return false;
    }
    let expression = matches!(
        key,
        "when" | "where" | "expression" | "all" | "any" | "not" | ""
    );
    if value.starts_with(['"', '\'']) {
        return expression
            && matches!(
                ExpressionParser::parse(value),
                Ok(codel_lang::Expression::Binary(..))
            );
    }
    if (key == "conditions" || key.is_empty())
        && (value == "*"
            || value.starts_with("!=")
            || value.starts_with(">=")
            || value.starts_with("> "))
    {
        return true;
    }
    if expression
        && (special(value) || flow && value.contains([',', '[', ']']))
        && ExpressionParser::parse(value).is_ok()
    {
        return true;
    }
    if flow && value.contains("${") && codel_lang::template(value).is_ok() {
        return true;
    }
    // Do not turn real YAML tags, aliases, anchors or collections into text.
    !key.is_empty()
        && !matches!(
            key,
            "when" | "expression" | "where" | "all" | "any" | "not" | "conditions"
        )
        && !value.starts_with(['&', '*', '!', '[', '{', '#'])
        && special(value)
}

fn scan_line(line: &str, line_no: usize, offset: usize, edits: &mut Vec<Edit>) {
    let mut s = line.trim_start();
    if let Some(rest) = s.strip_prefix("- ") {
        s = rest.trim_start();
    }
    let mut stack = Vec::new();
    let mut counted = 0;
    let mut column = 1;
    let mut key = "";
    while !s.is_empty() && !s.starts_with('#') {
        if s.starts_with(['[', '{']) {
            stack.push(key);
            s = s[1..].trim_start();
            continue;
        }
        if s.starts_with([']', '}']) {
            key = stack.pop().unwrap_or("");
            s = s[1..].trim_start();
        } else if s.starts_with(',') {
            key = stack.last().copied().unwrap_or("");
            s = s[1..].trim_start();
        } else {
            let n = s
                .bytes()
                .take_while(|c| c.is_ascii_alphanumeric() || b"_.-".contains(c))
                .count();
            if n > 0 && s[n..].starts_with(": ") {
                key = &s[..n];
                s = s[n + 1..].trim_start();
            }
            if s.starts_with(['[', '{']) {
                continue;
            }
            let flow = !stack.is_empty();
            let len = end(s, flow);
            if len == 0 {
                break;
            }
            let value = s[..len].trim_end();
            if needs_quotes(key, value, flow) {
                let start = line.len() - s.len();
                column += line[counted..start].chars().count();
                counted = start;
                edits.push(Edit {
                    line: line_no,
                    column,
                    range: offset + start..offset + start + value.len(),
                    replacement: json!(value).to_string(),
                });
            }
            if !flow {
                break;
            }
            s = s[len..].trim_start();
        }
    }
}

pub(crate) fn recovery(src: &str) -> Option<(String, Edit)> {
    if src.len() > 1 << 20 {
        return None;
    }
    let mut edits = Vec::new();
    let mut offset = 0;
    let mut block = None;
    for (i, line) in src.split_inclusive('\n').enumerate() {
        let text = line.trim_end_matches(['\r', '\n']);
        let indent = text.len() - text.trim_start().len();
        if !text.trim().is_empty() && block.is_none_or(|n| indent <= n) {
            let header = text.split_once(" #").map_or(text, |x| x.0).trim_end();
            block = header
                .rsplit_once(": ")
                .or_else(|| header.rsplit_once("- "))
                .filter(|(_, v)| matches!(v.trim(), ">" | "|" | ">-" | "|-" | ">+" | "|+"))
                .map(|_| indent);
            scan_line(text, i + 1, offset, &mut edits);
        }
        offset += line.len();
    }
    if edits.is_empty() {
        return None;
    }
    let result = replace(src, &edits);
    decode_raw(&result, None).ok()?;
    // Every edit must be a complete scalar token. This also protects text
    // inside block scalars and multiline quotes that resembles a YAML field.
    let mut parser = Parser::new_from_str(&result);
    let mut shift = 0isize;
    let mut previous = 0;
    for edit in &edits {
        if edit.line != previous {
            shift = 0;
            previous = edit.line;
        }
        loop {
            let (event, pos) = parser.next_token().ok()?;
            if pos.line() > edit.line || event == Event::StreamEnd {
                return None;
            }
            if let Event::Scalar(text, TScalarStyle::DoubleQuoted, 0, None) = event {
                if pos.line() == edit.line
                    && pos.col() + 1 == (edit.column as isize + shift) as usize
                    && text == src[edit.range.clone()]
                {
                    shift += (edit.replacement.len() - edit.range.len()) as isize;
                    break;
                }
            }
        }
    }
    Some((result, edits.remove(0)))
}

/// Prepare a source for formatting without changing the strict YAML reader.
pub fn quote_yaml_conflicts(src: &str) -> Option<String> {
    let mut edits = vec![];
    let repaired;
    let (text, before) = match decode_raw(src, Some(&mut edits)) {
        Ok(_) if edits.is_empty() => return None,
        Ok(before) => (src, before),
        Err(_) => {
            repaired = recovery(src)?.0;
            edits.clear();
            let before = decode_raw(&repaired, Some(&mut edits)).ok()?;
            if edits.is_empty() {
                return Some(repaired);
            }
            (repaired.as_str(), before)
        }
    };
    let out = replace(text, &edits);
    (decode_raw(&out, None).ok()? == before).then_some(out)
}
