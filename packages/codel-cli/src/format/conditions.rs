//! Render compiler suggestions at YAML condition positions only.
use super::Layout;
use codel::{decode_source, structured_condition, Value};
use codel_lang::{items, pairs};

pub(super) fn may_have_operator(text: &str) -> bool {
    text.contains('!') || text.contains("&&") || text.contains("||")
}

fn expression(text: &str) -> String {
    if decode_source(&format!("when: {text}"))
        .is_ok_and(|docs| docs == [codel_lang::json!({"when": text})])
    {
        text.to_owned()
    } else {
        Value::String(text.into()).to_string()
    }
}

// A group in a sequence starts on the same line as the dash.
fn block(value: &Value, indent: usize) -> String {
    if let Some(text) = value.as_str() {
        return expression(text);
    }
    let (op, children) = pairs(value).next().expect("compiler condition group");
    let mut result = format!("{op}:");
    for child in items(children) {
        result.push_str(&format!(
            "\n{:width$}- {}",
            "",
            block(child, indent + 4),
            width = indent + 2
        ));
    }
    result
}

// Handle a complete flow group or an existing YAML NOT as one unit. In
// particular, changing not: ["!x"] should leave x, not two nested groups.
fn rewrite(guard: &Value) -> Option<Value> {
    if let Some(text) = guard.as_str() {
        return structured_condition(text);
    }
    let (key, children) = pairs(guard).next()?;
    let mut updated = Vec::new();
    for child in children.as_array()? {
        let Some(new) = rewrite(child) else {
            updated.push(child.clone());
            continue;
        };
        if let Some(same) = new.get(key).and_then(Value::as_array) {
            if key == "not" {
                return same.first().cloned();
            }
            // Splice like operators in place without changing evaluation order.
            updated.extend_from_slice(same);
        } else {
            updated.push(new);
        }
    }
    (updated != items(children)).then(|| codel_lang::json!({(key): updated}))
}

fn group_edit(lines: &[String], col: usize) -> Option<String> {
    let header = lines.first()?.get(..col)?;
    if !matches!(header.trim(), "-" | "") {
        return None;
    }
    let raw = lines.join("\n");
    let fragment = raw.get(col..)?;
    if !fragment.starts_with("when:") || fragment.contains('#') {
        return None;
    }
    let docs = decode_source(fragment).ok()?;
    let guard = docs.first()?.get("when")?;
    let replacement = rewrite(guard)?;
    let rendered = block(&replacement, col + 2);
    Some(if replacement.is_string() {
        format!("{header}when: {rendered}")
    } else {
        format!("{header}when:\n{:width$}{rendered}", "", width = col + 2)
    })
}

fn edit(line: &mut String, col: usize, text: &str, value: &Value) -> Option<()> {
    let (offset, _) = line.char_indices().nth(col)?;
    let (prefix, rest) = line.split_at(offset);
    let old = match rest.chars().next()? {
        '\'' => format!("'{}'", text.replace('\'', "''")),
        '"' => Value::String(text.into()).to_string(),
        _ => text.into(),
    };
    let tail = rest.strip_prefix(&old)?;
    if !tail.trim().is_empty() && !tail.trim_start().starts_with('#') {
        // An inline sequence or mapping needs a flow-style replacement.
        if tail.trim_start().starts_with([',', ']', '}']) {
            line.replace_range(offset..offset + old.len(), &value.to_string());
        }
        return Some(());
    }
    let head = prefix.trim_end();
    let indent = head.len() - head.trim_start().len();
    if value.is_string() {
        *line = format!("{prefix}{}{tail}", block(value, 0));
    } else if matches!(head.trim(), "when:" | "- when:") {
        let depth = head.find("when:")? + 2;
        *line = format!("{head}{tail}\n{:depth$}{}", "", block(value, depth));
    } else if head.trim() == "-" {
        let group = block(value, indent + 2);
        let (key, body) = group.split_once('\n')?;
        *line = format!("{prefix}{key}{tail}\n{body}");
    }
    Some(())
}

// Validate the entire document stream. A YAML punctuation or indentation change
// must never move an adjacent field, alter a literal, or change a guard's type.
fn equivalent(before: &Value, after: &Value) -> bool {
    if before == after {
        return true;
    }
    if ["all", "any", "not"]
        .iter()
        .any(|k| before.get(*k).is_some())
        && rewrite(before).as_ref() == Some(after)
    {
        return true;
    }
    match (before, after) {
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| equivalent(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(k, v)| b.get(k).is_some_and(|w| equivalent(v, w)))
        }
        (Value::String(text), _) => structured_condition(text).as_ref() == Some(after),
        _ => false,
    }
}

pub(crate) fn format_conditions(src: &str) -> Option<String> {
    if !may_have_operator(src) {
        return None;
    }
    let layout = Layout::read(src)?;
    let mut lines: Vec<_> = src.lines().map(str::to_owned).collect();
    for (start, col, indices) in layout.conditions.into_iter().rev() {
        let guards = &layout.guards[indices];
        if !guards.iter().any(|(_, _, text)| may_have_operator(text)) {
            continue;
        }
        let mut end = start + 1;
        while end < lines.len() && lines[end].len() - lines[end].trim_start().len() > col {
            end += 1;
        }
        // Preserve literal and folded scalars. Edit individual lines if comments
        // prevent re-rendering the complete group.
        let body = &lines[start..end];
        let has_block = body
            .iter()
            .any(|s| s.trim_end().ends_with(['|', '>']) || s.contains("|-") || s.contains(">-"));
        if !has_block {
            if let Some(new) = group_edit(body, col) {
                lines.splice(start..end, [new]);
                continue;
            }
        }
        for (i, col, text) in guards.iter().rev() {
            if let (Some(line), Some(value)) = (lines.get_mut(*i), structured_condition(text)) {
                edit(line, *col, text, &value);
            }
        }
    }
    let out = lines.join("\n") + "\n";
    if out == src {
        return None;
    }
    let before = Value::Array(decode_source(src).ok()?);
    let after = Value::Array(decode_source(&out).ok()?);
    equivalent(&before, &after).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::normalized;

    #[test]
    fn converts_flow_guards_and_cancels_mixed_negations_in_one_pass() {
        let src = r#"pipeline:
  id: p
  decision:
    - when: {any: ['!facts.flag', '!exists(facts.flag)']}
      results: {outcome: REVIEW}
    - when: {not: ['!facts.flag']}
      results: {outcome: PASS}
    - default: true
      results: {outcome: DECLINE}
"#;
        let out = normalized(&format_conditions(&normalized(src).unwrap()).unwrap()).unwrap();
        assert!(
            out.contains("any:\n          - not:\n              - facts.flag"),
            "{out}"
        );
        assert!(out.contains("- when: facts.flag\n"), "{out}");
        assert!(format_conditions(&out).is_none());
        assert_eq!(normalized(&out).unwrap(), out);
    }

    #[test]
    fn leaves_block_scalars_comments_literal_text_and_comparison_operands_alone() {
        let src = r#"rule:
  - id: a
    name: "!facts.flag"
    when: |-
      !facts.flag
  - id: b
    when: '!facts.flag == facts.other' # keep
  - id: c
    when: facts.type != "!facts.flag"
  - id: d
    when: facts.type not in ["!facts.flag"]
"#;
        assert!(format_conditions(src).is_none());
    }
}
