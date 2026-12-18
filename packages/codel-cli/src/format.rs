mod conditions;
mod membership;
pub(super) use conditions::format_conditions;
pub(super) use membership::format_guards;
use std::collections::BTreeSet;
use yaml_rust2::{
    parser::{Event, Parser},
    scanner::{Scanner, TokenType},
};

#[derive(Clone, Copy, PartialEq)]
enum Section {
    Root,
    CompactResource,
    Guard,
    Resource,
    Ruleset,
    RuleRefs,
    Entries,
    Entry,
    Operations,
    Operation,
    Response,
    Groups,
    Group,
    Features,
    Feature,
    Query,
    Fields,
    Other,
}

impl Section {
    fn child(self, key: &str) -> Self {
        use Section::*;
        match (self, key) {
            (Root, "registry") => Entries,
            (Root, "rule" | "model" | "graph") => CompactResource,
            (Resource | CompactResource | Entry, "when") | (Guard, "all" | "any" | "not") => Guard,
            (Root, "provider") => CompactResource,
            (Root, "ruleset") => Ruleset,
            (Root, "pipeline" | "table" | "list" | "service" | "state" | "action") => Resource,
            (Resource, "step" | "decision" | "conclusion" | "row")
            | (Entry, "parallel" | "route") => Entries,
            (Resource, "operation") => Operations,
            (Resource, "rules") => RuleRefs,
            (Entry, "results")
            | (Resource | Entry | CompactResource, "set" | "params")
            | (Fields, "set") => Fields,
            (Operation, "response") => Response,
            (Response, "fields") | (Resource | CompactResource, "fields") => Fields,
            (Root, "feature_group") => Groups,
            (Root | Group, "feature") => Features,
            (Group, "source") | (Feature, "aggregate" | "temporal" | "lookup") => Query,
            (Query, "where" | "window") => Fields,
            _ => Other,
        }
    }

    // Adjacent scalar properties form a header. Keep each row's condition and
    // result together, and avoid splitting identifiers, filters or input fields.
    fn starts_section(self, key: &str) -> bool {
        use Section::*;
        match self {
            Root => !matches!(key, "name" | "description" | "version"),
            Resource => matches!(
                key,
                "when"
                    | "rules"
                    | "step"
                    | "decision"
                    | "conclusion"
                    | "columns"
                    | "row"
                    | "operation"
                    | "params"
                    | "fields"
            ),
            Group => matches!(key, "source" | "feature"),
            _ => false,
        }
    }
}

#[derive(Default)]
struct Layout {
    gaps: BTreeSet<usize>,
    guards: Vec<(usize, usize, String)>,
    conditions: Vec<(usize, usize, std::ops::Range<usize>)>,
    compact_fields: BTreeSet<usize>,
    expand: BTreeSet<usize>,
    rule_lists: BTreeSet<(usize, usize)>,
    ruleset_modes: Vec<(usize, usize)>,
}

// Use YAML events to distinguish declarations from import.features, fields
// named "where", and text inside comments or literal scalars.
impl Layout {
    fn read(src: &str) -> Option<Self> {
        let mut parser = Parser::new_from_str(src);
        let mut layout = Self::default();
        loop {
            let (event, pos) = parser.next_token().ok()?;
            match event {
                Event::StreamEnd => return Some(layout),
                Event::DocumentStart => {
                    if pos.line() > 1 {
                        layout.gaps.insert(pos.line() - 1);
                    }
                    layout.node(&mut parser, Section::Root)?;
                }
                _ => {}
            }
        }
    }

    fn node(
        &mut self,
        parser: &mut Parser<impl Iterator<Item = char>>,
        section: Section,
    ) -> Option<()> {
        use Section::*;
        let (event, start) = parser.next_token().ok()?;
        let mut first = true;
        match event {
            Event::MappingStart(..) => {
                let ruleset = section == Ruleset;
                let section = if ruleset { Resource } else { section };
                let (mut id, mut name, mut mode) = (None, None, None);
                let mut after_condition = false;
                let mut previous_identity = false;
                loop {
                    let (event, pos) = parser.next_token().ok()?;
                    let Event::Scalar(key, ..) = event else {
                        break;
                    };
                    let child = section.child(&key);
                    let identity = (matches!(section, Resource | Feature | Group)
                        && matches!(key.as_str(), "id" | "name" | "description"))
                        || (ruleset && key == "mode");
                    if (!first && matches!(section, CompactResource | Operation))
                        || (identity && previous_identity)
                    {
                        self.compact_fields.insert(pos.line() - 1);
                    } else if !first && (section.starts_section(&key) || after_condition) {
                        self.gaps.insert(pos.line() - 1);
                    }
                    previous_identity = identity;
                    after_condition = section == Resource && key == "when";
                    let before = self.guards.len();
                    self.node(parser, child)?;
                    if child == Guard && key == "when" && self.guards.len() > before {
                        self.conditions.push((
                            pos.line() - 1,
                            pos.col(),
                            before..self.guards.len(),
                        ));
                    }
                    if ruleset {
                        match key.as_str() {
                            // Use the next key so a multiline name stays intact.
                            "id" => id = Some(parser.peek().ok()?.1.line() - 1),
                            "name" => name = Some(parser.peek().ok()?.1.line() - 1),
                            "mode" => mode = Some(pos.line() - 1),
                            _ => {}
                        }
                    }
                    first = false;
                }
                if let (Some(after), Some(mode)) = (name.or(id), mode) {
                    if after != mode {
                        self.ruleset_modes.push((after, mode));
                    }
                }
            }
            Event::SequenceStart(..) => {
                if section == RuleRefs {
                    self.rule_lists.insert((start.line() - 1, start.col()));
                }
                let item = match section {
                    Resource | Ruleset | CompactResource | Guard => section,
                    Entries => Entry,
                    Groups => Group,
                    Features => Feature,
                    Operations => Operation,
                    _ => Other,
                };
                while !matches!(parser.peek().ok()?.0, Event::SequenceEnd) {
                    if section == RuleRefs && !first {
                        self.compact_fields.insert(parser.peek().ok()?.1.line() - 1);
                    } else if !matches!(item, Other | Guard) && !first {
                        self.gaps.insert(parser.peek().ok()?.1.line() - 1);
                    }
                    self.node(parser, item)?;
                    first = false;
                }
                parser.next_token().ok()?;
            }
            Event::Scalar(text, style, ..) if section == Guard => {
                use yaml_rust2::scanner::TScalarStyle::{Folded, Literal};
                if !matches!(style, Folded | Literal)
                    && (text.contains("in") || conditions::may_have_operator(&text))
                {
                    self.guards.push((start.line() - 1, start.col(), text));
                }
            }
            _ => return Some(()),
        }
        if !matches!(section, Root | Other | Guard) {
            self.expand.insert(start.line() - 1);
        }
        Some(())
    }

    fn apply(self, src: &str) -> Option<String> {
        let mut expanded = String::new();
        for (i, line) in src.lines().enumerate() {
            if self.expand.contains(&i) && line.contains(['{', '[']) {
                if let Some(block) = expand_line(line, |col| self.rule_lists.contains(&(i, col))) {
                    expanded.push_str(&block);
                    continue;
                }
            }
            expanded.push_str(line);
            expanded.push('\n');
        }
        // Inline declarations may have moved onto their own lines.
        let layout = if expanded == src {
            self
        } else {
            Self::read(&expanded)?
        };
        if layout.ruleset_modes.is_empty() {
            return Some(layout.space_sections(&expanded));
        }
        let reordered = layout.place_ruleset_modes(&expanded)?;
        Some(Self::read(&reordered)?.space_sections(&reordered))
    }

    fn place_ruleset_modes(&self, src: &str) -> Option<String> {
        let mut lines: Vec<_> = src.lines().map(str::to_owned).collect();
        for &(after, mode) in &self.ruleset_modes {
            // Keep comments on the following key and the sequence marker on
            // the first field, even when the item starts with "- mode: ...".
            let mut dest = with_comments(&lines, after.min(lines.len()));
            while dest > 0 && lines[dest - 1].is_empty() {
                dest -= 1;
            }
            let start = if lines[mode].trim_start().starts_with("- ") {
                let dash = lines[mode].find('-')?;
                lines[mode].replace_range(dash..=dash, " ");
                let first = lines[mode + 1..]
                    .iter_mut()
                    .find(|line| !line.is_empty() && !line.trim_start().starts_with('#'))?;
                first.get(dash..=dash)?;
                first.replace_range(dash..=dash, "-");
                mode
            } else {
                with_comments(&lines, mode)
            };
            if start >= dest {
                lines[dest..=mode].rotate_right(mode + 1 - start);
            } else if mode < dest {
                lines[start..dest].rotate_left(mode + 1 - start);
            }
        }
        lines.dedup_by(|a, b| a.is_empty() && b.is_empty());
        Some(lines.join("\n").trim_end().to_owned() + "\n")
    }

    fn space_sections(self, src: &str) -> String {
        let lines: Vec<_> = src.lines().collect();
        let with_comments = |i| with_comments(&lines, i);
        let gaps: BTreeSet<_> = self.gaps.into_iter().map(with_comments).collect();
        // Remove existing spacing between fields, including output from older fmt versions.
        let compact: BTreeSet<_> = self.compact_fields.into_iter().map(with_comments).collect();
        let mut out = String::new();
        for (i, line) in lines.into_iter().enumerate() {
            if line.is_empty() && compact.contains(&(i + 1)) {
                continue;
            }
            if gaps.contains(&i) && !out.is_empty() && !out.ends_with("\n\n") {
                out.push('\n');
            }
            out.push_str(line);
            out.push('\n');
        }
        out
    }
}

// A leading comment belongs to the declaration that follows it.
fn with_comments(lines: &[impl AsRef<str>], mut i: usize) -> usize {
    while i > 0
        && lines
            .get(i - 1)
            .is_some_and(|line| line.as_ref().trim_start().starts_with('#'))
    {
        i -= 1;
    }
    i
}

// Split only at YAML collection delimiters. Copy the original scalar spelling,
// including interpolation, Unicode, quoted commas and escaped quotes.
fn expand_line(line: &str, rule_list: impl Fn(usize) -> bool) -> Option<String> {
    use TokenType::*;
    let mut chars = line.chars();
    let mut cursor = 0;
    let mut indent = line.len() - line.trim_start().len();
    let mut out = String::new();
    let mut stack = Vec::new();
    let mut skip = 0;
    let mut dash = false;
    for token in Scanner::new(line.chars()) {
        if skip > 0 {
            match token.1 {
                FlowSequenceStart => skip += 1,
                FlowSequenceEnd => skip -= 1,
                _ => {}
            }
            continue;
        }
        if !matches!(
            token.1,
            FlowMappingStart | FlowSequenceStart | FlowMappingEnd | FlowSequenceEnd | FlowEntry
        ) {
            continue;
        }
        let len = token.0.index().checked_sub(cursor)?;
        let part: String = chars.clone().take(len).collect();
        let part = part.trim();
        // Expand ruleset.rules in evaluation order. Leave import paths,
        // tags and other scalar lists in their original style.
        if token.1 == FlowSequenceStart
            && !rule_list(token.0.col())
            && chars.clone().skip(len + 1).find(|c| !c.is_whitespace()) != Some('{')
        {
            skip = 1;
            continue;
        }
        chars.nth(len)?;
        cursor = token.0.index() + 1;
        if stack.is_empty() && !(part.ends_with(':') || part == "-") {
            return None;
        }
        if part == "-" {
            dash = true;
            indent += 2;
        } else if !part.is_empty() {
            // Mapping entries have already advanced past the sequence
            // indent. Scalar rule references sit at the sequence indent.
            out.push_str(&" ".repeat(if dash { indent.checked_sub(2)? } else { indent }));
            if dash || stack.last() == Some(&true) {
                out.push_str("- ");
                dash = false;
            }
            out.push_str(part);
            out.push('\n');
        }
        match token.1 {
            FlowSequenceStart | FlowMappingStart => {
                let sequence = token.1 == FlowSequenceStart;
                if !sequence && stack.last() == Some(&true) {
                    dash = true;
                }
                if part != "-" {
                    indent += 2;
                }
                stack.push(sequence);
            }
            FlowMappingEnd | FlowSequenceEnd => {
                stack.pop()?;
                indent = indent.checked_sub(2)?;
                if stack.is_empty() {
                    let tail = chars.as_str().trim();
                    if !tail.is_empty() {
                        if !tail.starts_with('#') {
                            return None;
                        }
                        let end = out.find('\n')?;
                        out.insert_str(end, &format!("  {tail}"));
                    }
                    return Some(out);
                }
            }
            _ => {}
        }
    }
    None
}

// Preserve comments, scalar styles and block contents. Only adopt a rewrite
// when the compiler decodes the entire document stream identically.
pub(super) fn normalized(src: &str) -> Result<String, codel::Error> {
    let docs = codel::decode_source(src)?;
    let mut result = String::new();
    let mut levels = vec![0];
    let mut blank = false;
    for line in src.lines() {
        let trimmed = line.trim_ascii();
        if trimmed.is_empty() {
            blank = !result.is_empty();
            continue;
        }
        if blank {
            result.push('\n');
            blank = false;
        }
        let indent = line.len() - line.trim_ascii_start().len();
        while levels.last().is_some_and(|n| *n > indent) {
            levels.pop();
        }
        if levels.last() != Some(&indent) {
            levels.push(indent);
        }
        result.push_str(&"  ".repeat(levels.len() - 1));
        result.push_str(trimmed);
        result.push('\n');
        // "- key:" also starts a mapping, one level inside the sequence.
        if trimmed.starts_with("- ") && trimmed.ends_with(':') {
            levels.push(indent + 2);
        }
    }
    let clean = src
        .lines()
        .map(str::trim_ascii_end)
        .collect::<Vec<_>>()
        .join("\n");
    let base = [result, format!("{}\n", clean.trim_end_matches('\n'))]
        .into_iter()
        .find(|candidate| codel::decode_source(candidate).as_ref() == Ok(&docs))
        .unwrap_or_else(|| src.to_owned());
    if let Some(formatted) = Layout::read(&base).and_then(|layout| layout.apply(&base)) {
        if formatted != base && codel::decode_source(&formatted).as_ref() == Ok(&docs) {
            return Ok(formatted);
        }
    }
    Ok(base)
}

#[cfg(test)]
mod tests {
    use super::normalized;

    #[test]
    fn separate_documents_sections_and_steps_but_keep_rows_together() {
        let source = r#"codel: "0.1"
import:
  pipelines: [review.yaml]
registry: [{pipeline: review, when: "true"}]
---
pipeline:
  id: review
  name: Review
  step: [{id: first, rule: check, next: second}, {id: second, rule: flag, next: end}]
  decision:
    - when:
        all:
          - facts.amount > 100
          - facts.active
      results: {outcome: REVIEW, actions: [{action: CHECK}]}
    # Default
    - default: true
      results: {outcome: PASS}
"#;
        let expected = r#"codel: "0.1"

import:
  pipelines: [review.yaml]

registry:
  - pipeline: review
    when: "true"

---
pipeline:
  id: review
  name: Review

  step:
    - id: first
      rule: check
      next: second

    - id: second
      rule: flag
      next: end

  decision:
    - when:
        all:
          - facts.amount > 100
          - facts.active
      results:
        outcome: REVIEW
        actions:
          - action: CHECK

    # Default
    - default: true
      results:
        outcome: PASS
"#;
        assert_eq!(normalized(source).unwrap(), expected);
        assert_eq!(normalized(expected).unwrap(), expected);
    }

    #[test]
    fn keep_rule_fields_together_and_separate_operations_and_table_rows() {
        let source = r#"rule:
  - id: check

    when: facts.enabled

    score: 10
  - id: flag
    when: facts.flag
    score: 5
ruleset:
  id: risk
  mode: ALL
  rules: [check, flag]
  conclusion:
    - when: total_score > 5
      signal: REVIEW
    - default: true
      signal: PASS
service:
  - id: checks
    from: checks
    operation:
      - id: verify
        read_only: true
      - id: record
table:
  id: limits
  columns: [facts.amount]
  row:
    - conditions: ["> 1"]
      signal: REVIEW
    - default: true
      signal: PASS
"#;
        let out = normalized(source).unwrap();
        for fragment in [
            "id: check\n    when: facts.enabled\n    score: 10\n\n  - id: flag",
            "score: 5\n\nruleset:",
            "mode: ALL\n\n  rules:\n    - check\n    - flag\n\n  conclusion:",
            "read_only: true\n\n      - id: record",
            "columns: [facts.amount]\n\n  row:",
        ] {
            assert!(out.contains(fragment), "{out}");
        }
        assert_eq!(out.matches("signal: REVIEW\n\n    - default:").count(), 2);
        assert_eq!(normalized(&out).unwrap(), out);
    }

    #[test]
    fn ruleset_mode_follows_name_or_id_and_keeps_its_comments() {
        let src = r#"ruleset:
  id: risk
  name: "Payment risk"
  description: "Score the payment"
  rules: [check, flag]
  conclusion:
    - default: true
      signal: PASS
  # Run both rules
  mode: ALL # scored
---
ruleset:
  - id: gate
    rules: [block]
    mode: VETO
  - id: second
    mode: VETO
    name: Second gate
    rules: [other]
"#;
        let out = normalized(src).unwrap();
        assert!(out.contains("  name: \"Payment risk\"\n  # Run both rules\n  mode: ALL # scored\n  description:"), "{out}");
        assert!(
            out.contains("  - id: gate\n    mode: VETO\n\n    rules:"),
            "{out}"
        );
        assert!(
            out.contains("    name: Second gate\n    mode: VETO\n\n    rules:"),
            "{out}"
        );
        assert_eq!(
            codel::decode_source(src).unwrap(),
            codel::decode_source(&out).unwrap()
        );
        assert_eq!(normalized(&out).unwrap(), out);
    }

    #[test]
    fn ruleset_mode_can_start_a_list_item_or_follow_a_multiline_name() {
        let src = "ruleset:\n  - mode: VETO\n    id: gate\n    name: |-\n      Check\n      eligibility\n    rules: [block]\n";
        let out = normalized(src).unwrap();
        assert_eq!(out, "ruleset:\n  - id: gate\n    name: |-\n      Check\n      eligibility\n    mode: VETO\n\n    rules:\n      - block\n");
        assert_eq!(normalized(&out).unwrap(), out);
    }

    #[test]
    fn inline_ruleset_mode_moves_without_reordering_rule_ids_or_unrelated_fields() {
        let src = "ruleset: {id: gate, name: Gate, rules: [z, a], mode: VETO}\nfields:\n  id: INTEGER\n  status: STRING\n  mode: STRING\n";
        let out = normalized(src).unwrap();
        assert!(
            out.contains("  name: Gate\n  mode: VETO\n\n  rules:\n    - z\n    - a\n"),
            "{out}"
        );
        assert!(out.ends_with("  id: INTEGER\n  status: STRING\n  mode: STRING\n"));
        assert_eq!(normalized(&out).unwrap(), out);
    }

    #[test]
    fn rule_references_keep_order_and_comments_without_expanding_imports() {
        let src = "import:\n  rules: [rules/check.yaml]\nruleset:\n  id: check\n  rules: ['z', a] # order\n";
        let out = normalized(src).unwrap();
        assert!(out.contains("  rules: [rules/check.yaml]"));
        assert!(
            out.contains("  rules:  # order\n    - 'z'\n    - a\n"),
            "{out}"
        );
        assert_eq!(normalized(&out).unwrap(), out);
        assert_eq!(
            normalized(&out.replace("    - a", "\n    - a")).unwrap(),
            out
        );
    }

    #[test]
    fn expand_service_fields_and_keep_the_group_source_separate() {
        let src = r#"service:
  - id: outbound
    from: outbound
    operation:
      - id: inspect

        response:
          fields: {complete: BOOLEAN, matched: BOOLEAN}
feature_group:
  - id: history
    from: events
    source:
      where: subject == facts.subject
    feature:
      - id: attempts
        aggregate:
          method: COUNT
"#;
        let out = normalized(src).unwrap();
        assert!(out.contains(
            "id: inspect\n        response:\n          fields:\n            complete: BOOLEAN\n            matched: BOOLEAN\n\nfeature_group:"
        ));
        assert!(out.contains("id: history\n    from: events\n\n    source:"));
        assert_eq!(normalized(&out).unwrap(), out);
    }

    #[test]
    fn compact_identity_fields_without_inserting_display_metadata() {
        for key in [
            "feature",
            "feature_group",
            "list",
            "model",
            "service",
            "graph",
            "state",
        ] {
            let source = format!(
                "{key}:\n  - id: a\n\n    name: 中文名称\n\n    description: Details\n  - id: b\n"
            );
            let expected = format!(
                "{key}:\n  - id: a\n    name: 中文名称\n    description: Details\n\n  - id: b\n"
            );
            assert_eq!(normalized(&source).unwrap(), expected);
            assert_eq!(normalized(&expected).unwrap(), expected);
        }
    }

    #[test]
    fn separate_external_items_and_expand_model_fields() {
        for key in ["model", "graph", "state", "list"] {
            let src = format!("{key}:\n  - id: a\n    name: first\n  - id: b\n    name: second\n");
            let out = normalized(&src).unwrap();
            assert!(out.contains("name: first\n\n  - id: b"));
            assert_eq!(normalized(&out).unwrap(), out);
        }
        let src = "model:\n  - id: m\n\n    params: {text: facts.text}\n\n    fields: {flag: BOOLEAN, risk: NUMBER}\n  - id: next\n";
        let out = normalized(src).unwrap();
        assert_eq!(out, "model:\n  - id: m\n    params:\n      text: facts.text\n    fields:\n      flag: BOOLEAN\n      risk: NUMBER\n\n  - id: next\n");
        assert_eq!(normalized(&out).unwrap(), out);
    }

    #[test]
    fn keep_graph_fields_together_and_separate_graphs() {
        let src = "graph:\n  - id: devices\n    name: links\n\n    start: facts.subject\n    relation: shared\n    target: restricted\n    hops: 2\n  - id: users\n    name: people\n";
        let out = normalized(src).unwrap();
        assert!(out.contains("name: links\n    start: facts.subject"));
        assert!(out.contains("hops: 2\n\n  - id: users"));
        assert_eq!(normalized(&out).unwrap(), out);
    }

    #[test]
    fn separate_services_and_preserve_plural_imports_and_step_selectors() {
        let src = r#"import:
  services: [shared.yaml]
service:
  - id: catalog
    from: catalog
    operation:
      - id: stock
        read_only: true
  - id: orders
    from: orders
    operation:
      - id: reserve
pipeline:
  id: buy
  step:
    - id: reserve
      service: orders.reserve
      next: end
"#;
        let out = normalized(src).unwrap();
        assert!(out.contains("  services: [shared.yaml]\n\nservice:\n  - id: catalog"));
        assert!(out.contains("read_only: true\n\n  - id: orders"));
        assert!(out.contains("      service: orders.reserve\n      next: end"));
        assert_eq!(normalized(&out).unwrap(), out);
    }

    #[test]
    fn compact_single_rule_preserves_comments_and_literal_text() {
        let source = r#"rule:
  id: flag
  description: |-
    First line

    Second line

  # Only flag active cases.
  when:
    all:
      - facts.active
      - facts.amount > 10

  set: {vars.flagged: true}
"#;
        let out = normalized(source).unwrap();
        assert!(out.contains("First line\n\n    Second line\n  # Only flag active cases.\n  when:"));
        assert!(out.contains("facts.amount > 10\n  set:\n    vars.flagged: true"));
        assert_eq!(normalized(&out).unwrap(), out);
    }

    #[test]
    fn compact_queries_preserve_quotes_and_nested_maps() {
        let src = r#"feature: [{id: orders, from: orders, name: 订单, aggregate: {method: COUNT, where: id == facts.id, window: {size: 1h, on: at}}}, {id: next, dependencies: [orders, count], expression: 'max(1, 2)'}]
"#;
        let expected = r#"feature:
  - id: orders
    from: orders
    name: 订单
    aggregate:
      method: COUNT
      where: id == facts.id
      window:
        size: 1h
        on: at

  - id: next
    dependencies: [orders, count]
    expression: 'max(1, 2)'
"#;
        assert_eq!(normalized(src).unwrap(), expected);
        assert_eq!(normalized(expected).unwrap(), expected);
    }

    #[test]
    fn separate_groups_without_rewriting_other_documents_or_literal_text() {
        let src = r#"import:
  features: [first.yaml, second.yaml]
---
feature_group:
  - id: one
    from: attempts
    source: {where: "id == 'a,b'"}
    feature:
      - {id: n, aggregate: {method: COUNT}}
  - id: two
    from: logins
    source: {where: "id == 'a,b'"}
    feature:
      - id: m
        description: |
          - name: example
          where: {inside: text}
        aggregate: {method: COUNT}
---
other:
  where: {untouched: 1}
"#;
        let out = normalized(src).unwrap();
        assert!(out.contains("method: COUNT\n\n  - id: two"), "{out}");
        assert!(out.contains("          - name: example\n          where: {inside: text}"));
        assert!(out.contains("  features: [first.yaml, second.yaml]"));
        assert!(out.contains("  where: {untouched: 1}"));
        assert_eq!(normalized(&out).unwrap(), out);
    }
}
