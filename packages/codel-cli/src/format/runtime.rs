use super::{expand_line, normalize, with_comments, Section};
use yaml_rust2::{
    parser::Event,
    scanner::{Marker, TScalarStyle},
};

// Treat these files as local YAML, never as a request to load the Runtime.
pub(crate) fn runtime_yaml(src: &str, catalog: bool) -> Result<String, codel::Error> {
    let invalid = || {
        if catalog {
            codel::err("E_CATALOG", "invalid Resource Catalog YAML")
        } else {
            codel::err("E_BINDING", "invalid YAML in bindings.yaml")
        }
    };
    let quoted = codel::quote_yaml_conflicts(src);
    let src = quoted.as_deref().unwrap_or(src);
    let docs = codel::decode_source(src).map_err(|_| invalid())?;
    let [doc] = docs.as_slice() else {
        return Err(invalid());
    };
    let root = if catalog && doc.get("schema_version").is_some() && doc.get("revision").is_some() {
        Section::Catalog
    } else if !catalog && doc["provider"].is_array() {
        Section::Bindings
    } else {
        return Err(invalid());
    };
    // An entire flow document has no parent key for the block expander.
    let block;
    let src = if src.trim().starts_with('{') && src.trim().lines().count() == 1 {
        let wrapped =
            expand_line(&format!("doc: {}", src.trim()), |_| false).ok_or_else(invalid)?;
        // The expander attaches a trailing comment to the synthetic parent.
        let mut lines = wrapped.lines();
        let comment = lines
            .next()
            .and_then(|s| s.strip_prefix("doc:"))
            .ok_or_else(invalid)?
            .trim();
        block = std::iter::once(comment)
            .filter(|s| !s.is_empty())
            .chain(lines)
            .map(|line| line.strip_prefix("  ").unwrap_or(line))
            .collect::<Vec<_>>()
            .join("\n");
        if codel::decode_source(&block).as_ref() != Ok(&docs) {
            return Err(invalid());
        }
        &block
    } else {
        src
    };
    normalize(src, root).map_err(|_| invalid())
}

#[derive(Default)]
pub(super) struct Edits {
    // Original line numbers. Keep group order and comments when moving the header.
    first: Option<usize>,
    header: [Option<usize>; 2],
    descriptions: Vec<(Marker, Marker, TScalarStyle, String)>,
}

impl Edits {
    pub(super) fn root_key(&mut self, key: &str, line: usize) {
        self.first.get_or_insert(line);
        match key {
            "schema_version" => self.header[0] = Some(line),
            "revision" => self.header[1] = Some(line),
            _ => {}
        }
    }

    pub(super) fn description(&mut self, key: Marker, next: &(Event, Marker)) {
        if let (Event::Scalar(text, style, ..), value) = next {
            if *style != TScalarStyle::DoubleQuoted {
                self.descriptions.push((key, *value, *style, text.clone()));
            }
        }
    }

    pub(super) fn apply(mut self, src: &str) -> Option<String> {
        let mut lines: Vec<_> = src.lines().map(str::to_owned).collect();
        // Visit right to left so several descriptions in a flow map keep their offsets.
        for (key, value, style, text) in self.descriptions.into_iter().rev() {
            let quoted = serde_json::to_string(&text).ok()?;
            let (start, count) = if matches!(style, TScalarStyle::Folded | TScalarStyle::Literal) {
                let start = key.line() - 1;
                let line = lines.get_mut(start)?;
                let marker = line.find(['|', '>'])?;
                let end = line[marker..]
                    .find(char::is_whitespace)
                    .map_or(line.len(), |i| marker + i);
                line.replace_range(marker..end, &quoted);
                let count = lines[start + 1..]
                    .iter()
                    .take_while(|s| s.is_empty() || s.len() - s.trim_start().len() > key.col())
                    .count();
                (start, count)
            } else {
                let start = value.line() - 1;
                let col = lines.get(start)?.char_indices().nth(value.col())?.0;
                let original = if style == TScalarStyle::SingleQuoted {
                    format!("'{}'", text.replace('\'', "''"))
                } else {
                    text
                };
                let (count, end) = scalar_end(&lines[start..], col, &original)?;
                let tail = lines[start + count][end..].to_owned();
                lines[start].truncate(col);
                lines[start].push_str(&quoted);
                lines[start].push_str(&tail);
                (start, count)
            };
            if count > 0 {
                lines.drain(start + 1..start + 1 + count);
                for line in self.header.iter_mut().flatten() {
                    if *line > start {
                        *line = line.checked_sub(count)?;
                    }
                }
            }
        }
        if let (Some(first), [Some(version), Some(revision)]) = (self.first, self.header) {
            if version == revision {
                return None;
            }
            // Pull whole lines, including end-of-line comments. The document
            // preamble stays above the first key.
            let mut blocks = [Vec::new(), Vec::new()];
            let mut keys = [(version, 0), (revision, 1)];
            keys.sort_unstable();
            for (line, slot) in keys.into_iter().rev() {
                lines.get(line)?;
                let start = with_comments(&lines, line).max(first);
                blocks[slot] = lines.drain(start..=line).collect();
            }
            lines.splice(first..first, blocks.into_iter().flatten());
            lines.dedup_by(|a, b| a.is_empty() && b.is_empty());
        }
        Some(lines.join("\n").trim_end().to_owned() + "\n")
    }
}

// YAML folds continuation lines in plain and single-quoted scalars. Match the
// spelling across those breaks and leave any comment or flow delimiter intact.
fn scalar_end(lines: &[String], start: usize, original: &str) -> Option<(usize, usize)> {
    if lines[0][start..].starts_with(original) {
        return Some((0, start + original.len()));
    }
    let mut expected = original
        .split_ascii_whitespace()
        .flat_map(str::chars)
        .peekable();
    for (i, line) in lines.iter().enumerate() {
        let offset = if i == 0 { start } else { 0 };
        for (j, ch) in line[offset..].char_indices() {
            if ch.is_ascii_whitespace() {
                continue;
            }
            if expected.next()? != ch {
                return None;
            }
            if expected.peek().is_none() {
                return Some((i, offset + j + ch.len_utf8()));
            }
        }
    }
    None
}
