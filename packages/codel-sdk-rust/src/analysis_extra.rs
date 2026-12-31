//! Extended static policy analysis helpers:
//! 1. Rule gap detection (`detect_rule_gaps`)
//! 2. Variable dataflow analysis (`analyze_dataflow`)
//! 3. DNF clause solver & schema synthesis for combinatorial/coverage-guided cases
//! 4. Executable counterexample generation (`generate_counterexamples`)
use crate::analysis::{
    co_satisfiable, compile_when, implies, is_bool_path, is_integer_path, is_required_path,
    is_unsatisfiable, to_dnf, Atom, ClauseDomain, Formula, NumOp, NumericDomain, OrdNum, ScalarOp,
    ScalarVal, Tri,
};
use crate::{Policy, Result, Unbound, Value};
use codel_lang::{items, pairs, text, Expression as E, Part, Program};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

const MAX_CYCLE_NODES: usize = 32;
const MAX_CYCLE_EDGES_VISITED: usize = 16_384;

// ---------------------------------------------------------------------------
// 1. Rule gap detection
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct Interval {
    lo: Option<(OrdNum, bool)>, // (bound, inclusive)
    hi: Option<(OrdNum, bool)>, // (bound, inclusive)
}

impl Interval {
    fn from_num_op(op: &NumOp, is_int: bool) -> Option<Self> {
        let (lo, hi) = match op {
            NumOp::Lt(n) => (None, Some((*n, false))),
            NumOp::Le(n) => (None, Some((*n, true))),
            NumOp::Gt(n) => (Some((*n, false)), None),
            NumOp::Ge(n) => (Some((*n, true)), None),
            NumOp::Eq(n) => (Some((*n, true)), Some((*n, true))),
            _ => return None,
        };
        let mut iv = Self { lo, hi };
        iv.normalize_int(is_int);
        Some(iv)
    }

    fn normalize_int(&mut self, is_int: bool) {
        if !is_int {
            return;
        }
        if let Some((n, inc)) = self.lo {
            if n.0.fract() == 0.0 && !inc && n.0.abs() < codel_lang::MAX_INT as f64 {
                if let Some(next) = OrdNum::new(n.0 + 1.0) {
                    self.lo = Some((next, true));
                }
            } else if n.0.fract() != 0.0 {
                if let Some(next) = OrdNum::new(n.0.ceil()) {
                    self.lo = Some((next, true));
                }
            }
        }
        if let Some((n, inc)) = self.hi {
            if n.0.fract() == 0.0 && !inc && n.0.abs() < codel_lang::MAX_INT as f64 {
                if let Some(prev) = OrdNum::new(n.0 - 1.0) {
                    self.hi = Some((prev, true));
                }
            } else if n.0.fract() != 0.0 {
                if let Some(prev) = OrdNum::new(n.0.floor()) {
                    self.hi = Some((prev, true));
                }
            }
        }
    }

    fn intersect(&self, other: &Self, is_int: bool) -> Option<Self> {
        let lo = match (self.lo, other.lo) {
            (None, x) | (x, None) => x,
            (Some((a, ai)), Some((b, bi))) => {
                if a > b {
                    Some((a, ai))
                } else if b > a {
                    Some((b, bi))
                } else {
                    Some((a, ai && bi))
                }
            }
        };
        let hi = match (self.hi, other.hi) {
            (None, x) | (x, None) => x,
            (Some((a, ai)), Some((b, bi))) => {
                if a < b {
                    Some((a, ai))
                } else if b < a {
                    Some((b, bi))
                } else {
                    Some((a, ai && bi))
                }
            }
        };
        let mut out = Self { lo, hi };
        out.normalize_int(is_int);
        if let (Some((l, li)), Some((h, hi))) = (out.lo, out.hi) {
            if l > h || (l == h && (!li || !hi)) {
                return None;
            }
        }
        Some(out)
    }
}

fn cmp_lo(a: Option<(OrdNum, bool)>, b: Option<(OrdNum, bool)>) -> std::cmp::Ordering {
    match (a, b) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, Some(_)) => std::cmp::Ordering::Less,
        (Some(_), None) => std::cmp::Ordering::Greater,
        (Some((av, ai)), Some((bv, bi))) => av.cmp(&bv).then_with(|| bi.cmp(&ai)),
    }
}

fn can_merge(a: Interval, b: Interval, is_int: bool) -> bool {
    let Some((ahi, ahi_inc)) = a.hi else {
        return true;
    };
    let Some((blo, blo_inc)) = b.lo else {
        return true;
    };
    if is_int && ahi.0.fract() == 0.0 && blo.0.fract() == 0.0 {
        let a_end = (ahi.0 as i64).saturating_sub(i64::from(!ahi_inc));
        let b_start = (blo.0 as i64).saturating_add(i64::from(!blo_inc));
        return b_start <= a_end.saturating_add(1);
    }
    if ahi > blo {
        true
    } else if ahi == blo {
        ahi_inc || blo_inc
    } else {
        false
    }
}

fn merge_intervals(mut ivs: Vec<Interval>, is_int: bool) -> Vec<Interval> {
    if ivs.is_empty() {
        return ivs;
    }
    ivs.sort_by(|a, b| cmp_lo(a.lo, b.lo));
    let mut merged: Vec<Interval> = Vec::new();
    for iv in ivs {
        if let Some(last) = merged.last_mut() {
            if can_merge(*last, iv, is_int) {
                last.hi = match (last.hi, iv.hi) {
                    (None, _) | (_, None) => None,
                    (Some((a, ai)), Some((b, bi))) => {
                        if a > b {
                            Some((a, ai))
                        } else if b > a {
                            Some((b, bi))
                        } else {
                            Some((a, ai || bi))
                        }
                    }
                };
                continue;
            }
        }
        merged.push(iv);
    }
    merged
}

fn fmt_num(n: OrdNum) -> Value {
    if n.0.fract() == 0.0 && n.0.abs() <= codel_lang::MAX_INT as f64 {
        json!(n.0 as i64)
    } else {
        json!(n.0)
    }
}

fn fmt_bound_interval(lo: Option<(OrdNum, bool)>, hi: Option<(OrdNum, bool)>) -> String {
    let l = match lo {
        None => "(-inf".to_string(),
        Some((n, true)) => format!("[{}", fmt_num(n)),
        Some((n, false)) => format!("({}", fmt_num(n)),
    };
    let r = match hi {
        None => "+inf)".to_string(),
        Some((n, true)) => format!("{}]", fmt_num(n)),
        Some((n, false)) => format!("{})", fmt_num(n)),
    };
    format!("{l}, {r}")
}

/// Extract pure single-field numeric intervals if `formula` only constrains `path`.
fn extract_single_field_intervals(
    formula: &Formula,
    is_int_fn: impl Fn(&str) -> bool,
) -> Vec<(String, Vec<Interval>)> {
    let Some(clauses) = to_dnf(formula, false) else {
        return Vec::new();
    };
    if clauses.is_empty() {
        return Vec::new();
    }
    let mut by_field: BTreeMap<String, Vec<Interval>> = BTreeMap::new();
    for clause in clauses {
        if clause.is_empty() {
            return Vec::new();
        }
        let mut field: Option<String> = None;
        let mut iv: Option<Interval> = None;
        let mut pure = true;
        for atom in &clause {
            let Atom::Numeric { path, op } = atom else {
                pure = false;
                break;
            };
            if matches!(op, NumOp::In(_) | NumOp::NotIn(_) | NumOp::Ne(_)) {
                pure = false;
                break;
            }
            if let Some(prev) = &field {
                if prev != path {
                    pure = false;
                    break;
                }
            } else {
                field = Some(path.clone());
            }
            let is_int = is_int_fn(path);
            let Some(next) = Interval::from_num_op(op, is_int) else {
                pure = false;
                break;
            };
            iv = Some(match iv {
                None => next,
                Some(prev) => match prev.intersect(&next, is_int) {
                    Some(i) => i,
                    None => {
                        pure = false;
                        break;
                    }
                },
            });
        }
        if pure {
            if let (Some(f), Some(interval)) = (field, iv) {
                by_field.entry(f).or_default().push(interval);
            }
        }
    }
    by_field.into_iter().collect()
}

/// Check if a formula constrains only a single boolean field to true/false.
fn extract_bool_values(p: &Program, formula: &Formula) -> Option<(String, BTreeSet<bool>)> {
    let clauses = to_dnf(formula, false)?;
    if clauses.is_empty() {
        return None;
    }
    let mut path_opt: Option<String> = None;
    let mut vals = BTreeSet::new();
    for clause in clauses {
        if clause.len() != 1 {
            return None;
        }
        match &clause[0] {
            Atom::Scalar {
                path,
                op: ScalarOp::Eq(ScalarVal::Bool(b)),
            } if is_bool_path(p, path) => {
                if path_opt.as_ref().is_some_and(|prev| prev != path) {
                    return None;
                }
                path_opt = Some(path.clone());
                vals.insert(*b);
            }
            _ => return None,
        }
    }
    path_opt.map(|path| (path, vals))
}

fn ruleset_score_bounds(policy: &Policy, id: &str) -> Option<(i64, i64)> {
    let set = policy.definition("ruleset", id)?;
    let (mut min, mut max) = (0i64, 0i64);
    for name in items(&set["rules"]) {
        let score = policy
            .definition("rule", text(name))
            .and_then(|r| r["score"].as_i64())
            .unwrap_or(0);
        min = min.checked_add(score.min(0))?;
        max = max.checked_add(score.max(0))?;
    }
    Some((min, max))
}

#[allow(clippy::too_many_arguments)]
fn analyze_interval_gaps(
    at: &str,
    path: &str,
    ivs: Vec<Interval>,
    is_int: bool,
    has_default: bool,
    check_tails: bool,
    domain_bounds: Option<(OrdNum, OrdNum)>,
    gaps: &mut Vec<Value>,
    warnings: &mut Vec<Value>,
) -> bool {
    let merged = merge_intervals(ivs, is_int);
    if merged.is_empty() {
        return false;
    }
    let mut full_covered = true;

    // Lower tail check
    if let Some((first_lo, first_inc)) = merged[0].lo {
        full_covered = false;
        if check_tails && !has_default {
            let skip = domain_bounds
                .is_some_and(|(dlo, _)| first_lo < dlo || (first_lo == dlo && first_inc));
            if !skip {
                let dlo = domain_bounds.map(|(lo, _)| (lo, true));
                let range_str = fmt_bound_interval(dlo, Some((first_lo, !first_inc)));
                let witness = OrdNum::new(first_lo.0 - if first_inc { 1.0 } else { 0.0 });
                let mut g = json!({
                    "code": "numeric_range_gap",
                    "certainty": "provable",
                    "at": at,
                    "field": path,
                    "missing_range": range_str,
                    "covered_by_default": false,
                    "reason": format!("numeric field '{path}' has uncovered lower range {range_str} without a default branch")
                });
                if let Some(w) = witness {
                    g["sample_value"] = fmt_num(w);
                }
                gaps.push(g);
                warnings.push(json!({
                    "code": "numeric_range_gap",
                    "certainty": "provable",
                    "at": at,
                    "field": path,
                    "message": format!("Gap at '{at}': '{path}' in {range_str} is uncovered.")
                }));
            } else if domain_bounds.is_some() {
                full_covered = true;
            }
        }
    }

    // Interior gaps & exact point boundary gaps
    for pair in merged.windows(2) {
        let a = pair[0];
        let b = pair[1];
        let (Some((ahi, ahi_inc)), Some((blo, blo_inc))) = (a.hi, b.lo) else {
            continue;
        };
        if is_int && ahi.0.fract() == 0.0 && blo.0.fract() == 0.0 {
            let Some(start) = (ahi.0 as i64).checked_add(i64::from(ahi_inc)) else {
                continue;
            };
            let Some(end) = (blo.0 as i64).checked_sub(i64::from(blo_inc)) else {
                continue;
            };
            if start > end {
                continue;
            }
            full_covered = false;
            if start == end {
                let certainty = if has_default { "uncertain" } else { "provable" };
                gaps.push(json!({
                    "code": "boundary_gap",
                    "certainty": certainty,
                    "at": at,
                    "field": path,
                    "missing_value": start,
                    "sample_value": start,
                    "missing_range": format!("[{start}, {start}]"),
                    "covered_by_default": has_default,
                    "reason": if has_default {
                        format!("exact integer boundary {path} == {start} falls through to default")
                    } else {
                        format!("exact integer boundary {path} == {start} is uncovered")
                    }
                }));
                if !has_default {
                    warnings.push(json!({
                        "code": "boundary_gap",
                        "certainty": "provable",
                        "at": at,
                        "field": path,
                        "message": format!("Boundary gap at '{at}': '{path} == {start}' is uncovered.")
                    }));
                }
            } else if !has_default {
                let range_str = format!("[{start}, {end}]");
                gaps.push(json!({
                    "code": "numeric_range_gap",
                    "certainty": "provable",
                    "at": at,
                    "field": path,
                    "missing_range": range_str,
                    "sample_value": start,
                    "covered_by_default": false,
                    "reason": format!("numeric field '{path}' has uncovered integer range {range_str}")
                }));
                warnings.push(json!({
                    "code": "numeric_range_gap",
                    "certainty": "provable",
                    "at": at,
                    "field": path,
                    "message": format!("Gap at '{at}': '{path}' in {range_str} is uncovered.")
                }));
            }
        } else if ahi == blo && !ahi_inc && !blo_inc {
            full_covered = false;
            let certainty = if has_default { "uncertain" } else { "provable" };
            let val = fmt_num(ahi);
            gaps.push(json!({
                "code": "boundary_gap",
                "certainty": certainty,
                "at": at,
                "field": path,
                "missing_value": val,
                "sample_value": val,
                "missing_range": format!("[{val}, {val}]"),
                "covered_by_default": has_default,
                "reason": if has_default {
                    format!("exact boundary {path} == {val} falls through to default")
                } else {
                    format!("exact boundary {path} == {val} is uncovered")
                }
            }));
            if !has_default {
                warnings.push(json!({
                    "code": "boundary_gap",
                    "certainty": "provable",
                    "at": at,
                    "field": path,
                    "message": format!("Boundary gap at '{at}': '{path} == {val}' is uncovered.")
                }));
            }
        } else if ahi < blo {
            full_covered = false;
            if !has_default {
                let range_str = fmt_bound_interval(Some((ahi, !ahi_inc)), Some((blo, !blo_inc)));
                let sample = OrdNum::new((ahi.0 + blo.0) / 2.0).map(fmt_num);
                let mut g = json!({
                    "code": "numeric_range_gap",
                    "certainty": "provable",
                    "at": at,
                    "field": path,
                    "missing_range": range_str,
                    "covered_by_default": false,
                    "reason": format!("numeric field '{path}' has uncovered range {range_str}")
                });
                if let Some(s) = sample {
                    g["sample_value"] = s;
                }
                gaps.push(g);
                warnings.push(json!({
                    "code": "numeric_range_gap",
                    "certainty": "provable",
                    "at": at,
                    "field": path,
                    "message": format!("Gap at '{at}': '{path}' in {range_str} is uncovered.")
                }));
            }
        }
    }

    // Upper tail check
    if let Some((last_hi, last_inc)) = merged.last().unwrap().hi {
        let skip =
            domain_bounds.is_some_and(|(_, dhi)| last_hi > dhi || (last_hi == dhi && last_inc));
        if !skip {
            full_covered = false;
            if check_tails && !has_default {
                let dhi = domain_bounds.map(|(_, hi)| (hi, true));
                let range_str = fmt_bound_interval(Some((last_hi, !last_inc)), dhi);
                let witness = OrdNum::new(last_hi.0 + if last_inc { 1.0 } else { 0.0 });
                let mut g = json!({
                    "code": "numeric_range_gap",
                    "certainty": "provable",
                    "at": at,
                    "field": path,
                    "missing_range": range_str,
                    "covered_by_default": false,
                    "reason": format!("numeric field '{path}' has uncovered upper range {range_str} without a default branch")
                });
                if let Some(w) = witness {
                    g["sample_value"] = fmt_num(w);
                }
                gaps.push(g);
                warnings.push(json!({
                    "code": "numeric_range_gap",
                    "certainty": "provable",
                    "at": at,
                    "field": path,
                    "message": format!("Gap at '{at}': '{path}' in {range_str} is uncovered.")
                }));
            }
        }
    }

    full_covered
}

pub(crate) fn detect_rule_gaps(policy: &Policy, warnings: &mut Vec<Value>) -> Vec<Value> {
    let p = &policy.0;
    let mut gaps = Vec::new();

    let mut check_row_list = |at: &str, rows: &[Value], score_bounds: Option<(i64, i64)>| {
        if rows.is_empty() {
            return;
        }
        let mut has_default = false;
        let mut num_by_field: BTreeMap<String, Vec<Interval>> = BTreeMap::new();
        let mut bool_by_field: BTreeMap<String, BTreeSet<bool>> = BTreeMap::new();
        let mut non_default_count = 0usize;
        let mut all_pure_single_field = true;

        for row in rows {
            let when = &row["when"];
            let f = compile_when(p, when);
            if row["default"] == true || when == "true" || matches!(f, Formula::True) {
                has_default = true;
                continue;
            }
            if matches!(f, Formula::False) {
                continue;
            }
            non_default_count += 1;
            let num_ivs = extract_single_field_intervals(&f, |path| is_integer_path(p, path));
            if !num_ivs.is_empty() {
                for (path, ivs) in num_ivs {
                    num_by_field.entry(path).or_default().extend(ivs);
                }
            } else if let Some((path, vals)) = extract_bool_values(p, &f) {
                bool_by_field.entry(path).or_default().extend(vals);
            } else {
                all_pure_single_field = false;
            }
        }

        // A hole in a projection onto one field can be covered by another row.
        // Report only the structural fallback check for mixed predicates.
        if !all_pure_single_field || num_by_field.len() + bool_by_field.len() > 1 {
            num_by_field.clear();
            bool_by_field.clear();
        }
        let mut exhaustive_numeric = false;
        let mut exhaustive_bool = false;
        let mut emitted_specific = false;
        let before = gaps.len();

        for (path, ivs) in num_by_field {
            let is_int = is_integer_path(p, &path);
            let bounds = if path == "total_score" {
                score_bounds.and_then(|(lo, hi)| {
                    if lo <= hi {
                        Some((OrdNum::new(lo as f64)?, OrdNum::new(hi as f64)?))
                    } else {
                        None
                    }
                })
            } else {
                None
            };
            let covered = analyze_interval_gaps(
                at,
                &path,
                ivs,
                is_int,
                has_default,
                true,
                bounds,
                &mut gaps,
                warnings,
            );
            if covered && all_pure_single_field {
                exhaustive_numeric = true;
            }
        }

        for (path, vals) in bool_by_field {
            if vals.contains(&true) && vals.contains(&false) {
                if all_pure_single_field {
                    exhaustive_bool = true;
                }
            } else if !has_default {
                let missing: Vec<bool> = [false, true]
                    .into_iter()
                    .filter(|b| !vals.contains(b))
                    .collect();
                gaps.push(json!({
                    "code": "boolean_gap",
                    "certainty": "provable",
                    "at": at,
                    "field": path,
                    "missing_values": missing,
                    "sample_value": missing[0],
                    "covered_by_default": false,
                    "reason": format!("boolean field '{path}' is missing branch {:?}", missing)
                }));
                warnings.push(json!({
                    "code": "boolean_gap",
                    "certainty": "provable",
                    "at": at,
                    "field": path,
                    "message": format!("Gap at '{at}': boolean '{path}' misses branch {:?}.", missing)
                }));
            }
        }

        if gaps.len() > before {
            emitted_specific = true;
        }

        if !has_default
            && non_default_count > 0
            && !exhaustive_numeric
            && !exhaustive_bool
            && !emitted_specific
        {
            gaps.push(json!({
                "code": "missing_default",
                "certainty": "provable",
                "at": at,
                "covered_by_default": false,
                "reason": format!("'{at}' has no default/catch-all branch and conditions are not proven exhaustive")
            }));
            warnings.push(json!({
                "code": "missing_default",
                "certainty": "provable",
                "at": at,
                "message": format!("Missing default branch at '{at}'.")
            }));
        }
    };

    for (id, pipe) in policy.resources("pipeline") {
        check_row_list(
            &format!("pipeline/{id}/decision"),
            items(&pipe["decision"]),
            None,
        );
        for step in items(&pipe["step"]) {
            let step_id = text(&step["id"]);
            if step.get("route").is_some() {
                check_row_list(
                    &format!("pipeline/{id}/{step_id}"),
                    items(&step["route"]),
                    None,
                );
            }
        }
    }
    for (id, set) in policy.resources("ruleset") {
        let bounds = ruleset_score_bounds(policy, id);
        check_row_list(
            &format!("ruleset/{id}/conclusion"),
            items(&set["conclusion"]),
            bounds,
        );
    }
    for (id, _) in policy.resources("table") {
        if let Some(rows) = policy.table_rows(id) {
            check_row_list(&format!("table/{id}/rows"), rows, None);
        }
    }

    // Peer rules within a ruleset writing the same vars.* variable with pure
    // single-field numeric intervals on the same field (avoiding discrete `in [...]`
    // and multi-field rules like pricing's grade_a_rate / grade_b_rate).
    for (set_id, set) in policy.resources("ruleset") {
        let mut by_var: BTreeMap<String, Vec<(&str, Formula)>> = BTreeMap::new();
        for rname in items(&set["rules"]).iter().map(text) {
            let Some(rule) = policy.definition("rule", rname) else {
                continue;
            };
            let reads = rule_all_var_reads(p, rule);
            let f = compile_when(p, &rule["when"]);
            for (k, _) in pairs(&rule["set"]) {
                if k.starts_with("vars.") && !reads.contains(k) {
                    by_var
                        .entry(k.clone())
                        .or_default()
                        .push((rname, f.clone()));
                }
            }
        }
        for (var_name, writers) in by_var {
            if writers.len() < 2 {
                continue;
            }
            let mut single_field: Option<String> = None;
            let mut all_ivs = Vec::new();
            let mut valid = true;
            for (_, f) in &writers {
                let extracted = extract_single_field_intervals(f, |path| is_integer_path(p, path));
                if extracted.len() != 1 {
                    valid = false;
                    break;
                }
                let (field, ivs) = extracted.into_iter().next().unwrap();
                if single_field.as_ref().is_some_and(|prev| prev != &field) {
                    valid = false;
                    break;
                }
                single_field = Some(field);
                all_ivs.extend(ivs);
            }
            if valid {
                if let Some(field) = single_field {
                    let is_int = is_integer_path(p, &field);
                    analyze_interval_gaps(
                        &format!("ruleset/{set_id}/{var_name}"),
                        &field,
                        all_ivs,
                        is_int,
                        false,
                        false, // only interior / exact boundary gaps for peer writers
                        None,
                        &mut gaps,
                        warnings,
                    );
                }
            }
        }
    }

    gaps
}

// ---------------------------------------------------------------------------
// 2. Variable dataflow analysis
// ---------------------------------------------------------------------------

fn expr_var_reads_with_guard(
    expr: &E,
    guarded_in: &BTreeSet<String>,
    all_reads: &mut BTreeSet<String>,
    unguarded_reads: &mut BTreeSet<String>,
    exists_guards: &mut BTreeSet<String>,
) {
    match expr {
        E::FieldAccess(parts) if parts.len() >= 2 && parts[0] == "vars" => {
            let v = format!("vars.{}", parts[1]);
            all_reads.insert(v.clone());
            if !guarded_in.contains(&v) {
                unguarded_reads.insert(v);
            }
        }
        E::Call(name, args) if name == "exists" && args.len() == 1 => {
            if let E::FieldAccess(parts) = &args[0] {
                if parts.len() >= 2 && parts[0] == "vars" {
                    let v = format!("vars.{}", parts[1]);
                    all_reads.insert(v.clone());
                    exists_guards.insert(v);
                    return;
                }
            }
            for arg in args {
                expr_var_reads_with_guard(
                    arg,
                    guarded_in,
                    all_reads,
                    unguarded_reads,
                    exists_guards,
                );
            }
        }
        E::Binary(l, codel_lang::Operator::And, r) => {
            let mut local_guarded = guarded_in.clone();
            let mut left_exists = BTreeSet::new();
            expr_var_reads_with_guard(
                l,
                &local_guarded,
                all_reads,
                unguarded_reads,
                &mut left_exists,
            );
            local_guarded.extend(left_exists.iter().cloned());
            exists_guards.extend(left_exists);
            expr_var_reads_with_guard(r, &local_guarded, all_reads, unguarded_reads, exists_guards);
        }
        E::Binary(l, _, r) => {
            expr_var_reads_with_guard(l, guarded_in, all_reads, unguarded_reads, exists_guards);
            expr_var_reads_with_guard(r, guarded_in, all_reads, unguarded_reads, exists_guards);
        }
        E::Unary(_, inner) => {
            expr_var_reads_with_guard(inner, guarded_in, all_reads, unguarded_reads, exists_guards);
        }
        E::Call(_, args) => {
            for arg in args {
                expr_var_reads_with_guard(
                    arg,
                    guarded_in,
                    all_reads,
                    unguarded_reads,
                    exists_guards,
                );
            }
        }
        _ => {}
    }
}

fn when_var_reads_with_guard(
    p: &Program,
    when: &Value,
    guarded_in: &BTreeSet<String>,
    all_reads: &mut BTreeSet<String>,
    unguarded_reads: &mut BTreeSet<String>,
    exists_guards: &mut BTreeSet<String>,
) {
    if let Some(s) = when.as_str() {
        if let Some(e) = p.expressions.get(s) {
            expr_var_reads_with_guard(e, guarded_in, all_reads, unguarded_reads, exists_guards);
        }
        return;
    }
    if let Some(obj) = when.as_object() {
        if let Some(arr) = obj.get("all").and_then(Value::as_array) {
            let mut local_guarded = guarded_in.clone();
            for item in arr {
                let mut item_exists = BTreeSet::new();
                when_var_reads_with_guard(
                    p,
                    item,
                    &local_guarded,
                    all_reads,
                    unguarded_reads,
                    &mut item_exists,
                );
                local_guarded.extend(item_exists.iter().cloned());
                exists_guards.extend(item_exists);
            }
            return;
        }
        for (_, child) in obj {
            for item in items(child) {
                when_var_reads_with_guard(
                    p,
                    item,
                    guarded_in,
                    all_reads,
                    unguarded_reads,
                    exists_guards,
                );
            }
        }
    }
}

fn value_var_reads(
    p: &Program,
    v: &Value,
    guarded_in: &BTreeSet<String>,
    all_reads: &mut BTreeSet<String>,
    unguarded_reads: &mut BTreeSet<String>,
) {
    match v {
        Value::String(s) => {
            if let Some(parts) = p.templates.get(s) {
                for part in parts {
                    if let Part::Expr(name) = part {
                        if let Some(e) = p.expressions.get(name) {
                            let mut ex = BTreeSet::new();
                            expr_var_reads_with_guard(
                                e,
                                guarded_in,
                                all_reads,
                                unguarded_reads,
                                &mut ex,
                            );
                        }
                    }
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                value_var_reads(p, item, guarded_in, all_reads, unguarded_reads);
            }
        }
        Value::Object(map) => {
            for val in map.values() {
                value_var_reads(p, val, guarded_in, all_reads, unguarded_reads);
            }
        }
        _ => {}
    }
}

fn rule_all_var_reads(p: &Program, rule: &Value) -> BTreeSet<String> {
    let mut all = BTreeSet::new();
    let mut unguarded = BTreeSet::new();
    let mut ex = BTreeSet::new();
    let empty = BTreeSet::new();
    when_var_reads_with_guard(p, &rule["when"], &empty, &mut all, &mut unguarded, &mut ex);
    for (_, val) in pairs(&rule["set"]) {
        value_var_reads(p, val, &ex, &mut all, &mut unguarded);
    }
    all
}

#[derive(Debug, Clone)]
struct WriteSite {
    var: String,
    rule_id: Option<String>,
    ruleset: Option<String>,
    order_idx: usize,
    guard: Formula,
}

#[derive(Debug, Clone)]
struct VarDepEdge {
    from: String,
    to: String,
    rule_id: String,
    order_idx: usize,
    guard: Formula,
}

struct DataflowState {
    uninitialized_reads: Vec<Value>,
    dead_writes: Vec<Value>,
    overwrites: Vec<Value>,
    cycles: Vec<Value>,
    seen_uninit: BTreeSet<(String, String, String, &'static str)>,
    seen_overwrite: BTreeSet<(String, String, String, String)>,
    seen_cycle: BTreeSet<(String, Vec<String>)>,
    seen_dead: BTreeSet<(String, String, String)>,
}

#[allow(clippy::too_many_arguments)]
fn analyze_ruleset_dataflow(
    policy: &Policy,
    set_id: &str,
    set: &Value,
    prior_writes: &[WriteSite],
    prior_uncond: &BTreeSet<String>,
    downstream_reads: &BTreeSet<String>,
    pipeline_ctx: Option<&str>,
    state: &mut DataflowState,
    warnings: &mut Vec<Value>,
) -> (Vec<WriteSite>, BTreeSet<String>, BTreeSet<String>) {
    let p = &policy.0;
    let mode = if set["mode"] == "VETO" { "VETO" } else { "ALL" };
    let rule_ids: Vec<&str> = items(&set["rules"]).iter().map(text).collect();

    let mut writes_so_far: Vec<WriteSite> = prior_writes.to_vec();
    let mut uncond_vars: BTreeSet<String> = prior_uncond.clone();
    let mut local_reads_all: BTreeSet<String> = BTreeSet::new();
    let mut last_unseen: BTreeMap<String, WriteSite> = BTreeMap::new();
    let mut dep_edges: Vec<VarDepEdge> = Vec::new();
    let mut local_writes: Vec<WriteSite> = Vec::new();

    let mut rule_read_sets: Vec<BTreeSet<String>> = Vec::with_capacity(rule_ids.len());
    for rname in &rule_ids {
        if let Some(rule) = policy.definition("rule", rname) {
            rule_read_sets.push(rule_all_var_reads(p, rule));
        } else {
            rule_read_sets.push(BTreeSet::new());
        }
    }
    let mut conclusion_reads = BTreeSet::new();
    for row in items(&set["conclusion"]) {
        let mut u = BTreeSet::new();
        let mut ex = BTreeSet::new();
        when_var_reads_with_guard(
            p,
            &row["when"],
            &BTreeSet::new(),
            &mut conclusion_reads,
            &mut u,
            &mut ex,
        );
    }

    for (idx, rname) in rule_ids.iter().enumerate() {
        let Some(rule) = policy.definition("rule", rname) else {
            continue;
        };
        let rf = compile_when(p, &rule["when"]);
        let mut r_all = BTreeSet::new();
        let mut r_unguarded = BTreeSet::new();
        let mut r_exists = BTreeSet::new();
        when_var_reads_with_guard(
            p,
            &rule["when"],
            &uncond_vars,
            &mut r_all,
            &mut r_unguarded,
            &mut r_exists,
        );
        let mut set_guarded = uncond_vars.clone();
        set_guarded.extend(r_exists.iter().cloned());
        let mut set_all = BTreeSet::new();
        let mut set_unguarded = BTreeSet::new();
        for (_, val) in pairs(&rule["set"]) {
            value_var_reads(p, val, &set_guarded, &mut set_all, &mut set_unguarded);
        }
        r_all.extend(set_all.iter().cloned());
        local_reads_all.extend(r_all.iter().cloned());

        // A presence check may intentionally precede a write. The check itself
        // never dereferences an absent value. Report an impossible positive
        // guard separately from an unguarded variable read.
        for var in &r_all {
            if !r_unguarded.contains(var) && !set_unguarded.contains(var) {
                let required = Formula::Atom(Atom::Exists {
                    path: var.clone(),
                    positive: true,
                });
                if implies(p, &rf, &required) != Tri::True
                    || writes_so_far.iter().any(|w| &w.var == var)
                {
                    continue;
                }
            }
            let writers: Vec<&WriteSite> = writes_so_far.iter().filter(|w| &w.var == var).collect();
            if writers.is_empty() {
                let key = (
                    set_id.to_owned(),
                    (*rname).to_owned(),
                    var.clone(),
                    "no_writer",
                );
                if state.seen_uninit.insert(key) {
                    let loc = format!("ruleset/{set_id}/rule/{rname}");
                    state.uninitialized_reads.push(json!({
                        "code": "uninitialized_read",
                        "certainty": "provable",
                        "variable": var,
                        "ruleset": set_id,
                        "rule": rname,
                        "pipeline": pipeline_ctx,
                        "location": loc,
                        "reason": format!("'{var}' is read in rule '{rname}' before any writer initializes it")
                    }));
                    warnings.push(json!({
                        "code": "uninitialized_read",
                        "certainty": "provable",
                        "variable": var,
                        "location": loc,
                        "message": format!("Variable '{var}' is read in rule '{rname}' before initialization.")
                    }));
                }
                continue;
            }
            if uncond_vars.contains(var) {
                continue;
            }
            let all_disjoint = writers
                .iter()
                .all(|w| co_satisfiable(p, &w.guard, &rf) == Tri::False);
            if all_disjoint {
                let key = (
                    set_id.to_owned(),
                    (*rname).to_owned(),
                    var.clone(),
                    "disjoint",
                );
                if state.seen_uninit.insert(key) {
                    let loc = format!("ruleset/{set_id}/rule/{rname}");
                    state.uninitialized_reads.push(json!({
                        "code": "uninitialized_read",
                        "certainty": "provable",
                        "variable": var,
                        "ruleset": set_id,
                        "rule": rname,
                        "pipeline": pipeline_ctx,
                        "location": loc,
                        "reason": format!("all earlier writers of '{var}' are mutually exclusive with rule '{rname}'")
                    }));
                    warnings.push(json!({
                        "code": "uninitialized_read",
                        "certainty": "provable",
                        "variable": var,
                        "location": loc,
                        "message": format!("Variable '{var}' in rule '{rname}' cannot be initialized by any earlier compatible writer.")
                    }));
                }
            } else if r_unguarded.contains(var) || set_unguarded.contains(var) {
                let any_implies = writers
                    .iter()
                    .any(|w| implies(p, &rf, &w.guard) == Tri::True);
                if !any_implies {
                    let key = (
                        set_id.to_owned(),
                        (*rname).to_owned(),
                        var.clone(),
                        "unguarded",
                    );
                    if state.seen_uninit.insert(key) {
                        state.uninitialized_reads.push(json!({
                            "code": "uninitialized_read",
                            "certainty": "uncertain",
                            "variable": var,
                            "ruleset": set_id,
                            "rule": rname,
                            "pipeline": pipeline_ctx,
                            "location": format!("ruleset/{set_id}/rule/{rname}"),
                            "reason": format!("'{var}' is read in rule '{rname}' without an exists({var}) guard and no prior unconditional writer")
                        }));
                    }
                }
            }
        }

        for var in &r_all {
            last_unseen.remove(var);
        }

        let mut rule_written_vars = Vec::new();
        for (k, val) in pairs(&rule["set"]) {
            if !k.starts_with("vars.") {
                continue;
            }
            rule_written_vars.push(k.clone());
            let mut val_reads = BTreeSet::new();
            let mut val_u = BTreeSet::new();
            value_var_reads(p, val, &BTreeSet::new(), &mut val_reads, &mut val_u);
            for from in val_reads {
                if from != *k {
                    dep_edges.push(VarDepEdge {
                        from,
                        to: k.clone(),
                        rule_id: (*rname).to_owned(),
                        order_idx: idx,
                        guard: rf.clone(),
                    });
                }
            }

            if mode == "ALL" {
                if let Some(prev) = last_unseen.get(k) {
                    if prev.ruleset.as_deref() == Some(set_id)
                        && implies(p, &prev.guard, &rf) == Tri::True
                    {
                        let key = (
                            set_id.to_owned(),
                            prev.rule_id.clone().unwrap_or_default(),
                            (*rname).to_owned(),
                            k.clone(),
                        );
                        if state.seen_overwrite.insert(key) {
                            let loc = format!("ruleset/{set_id}");
                            state.overwrites.push(json!({
                                "code": "overwrite_write",
                                "certainty": "provable",
                                "variable": k,
                                "ruleset": set_id,
                                "overwritten_rule": prev.rule_id,
                                "overwriting_rule": rname,
                                "location": loc,
                                "reason": format!("rule '{rname}' unconditionally overwrites '{k}' written by '{}' without any intervening read", prev.rule_id.as_deref().unwrap_or("?"))
                            }));
                            warnings.push(json!({
                                "code": "overwrite_write",
                                "certainty": "provable",
                                "variable": k,
                                "location": loc,
                                "message": format!("Rule '{rname}' overwrites '{k}' from '{}' without reading it.", prev.rule_id.as_deref().unwrap_or("?"))
                            }));
                        }
                    }
                }
            }

            let ws = WriteSite {
                var: k.clone(),
                rule_id: Some((*rname).to_owned()),
                ruleset: Some(set_id.to_owned()),
                order_idx: idx,
                guard: rf.clone(),
            };
            if mode == "ALL" {
                last_unseen.insert(k.clone(), ws.clone());
            }
            if matches!(rf, Formula::True) && mode == "ALL" {
                uncond_vars.insert(k.clone());
            }
            writes_so_far.push(ws.clone());
            local_writes.push(ws);
        }

        for var in rule_written_vars {
            let read_later = rule_read_sets[idx + 1..].iter().any(|s| s.contains(&var))
                || conclusion_reads.contains(&var)
                || downstream_reads.contains(&var);
            if !read_later {
                let key = (set_id.to_owned(), (*rname).to_owned(), var.clone());
                if state.seen_dead.insert(key) {
                    let loc = format!("ruleset/{set_id}/rule/{rname}");
                    state.dead_writes.push(json!({
                        "code": "dead_write",
                        "certainty": "provable",
                        "variable": var,
                        "ruleset": set_id,
                        "rule": rname,
                        "location": loc,
                        "reason": format!("'{var}' written by rule '{rname}' is never read downstream")
                    }));
                    warnings.push(json!({
                        "code": "dead_write",
                        "certainty": "provable",
                        "variable": var,
                        "location": loc,
                        "message": format!("Dead write to '{var}' in rule '{rname}'.")
                    }));
                }
            }
        }
    }

    for var in &conclusion_reads {
        if !writes_so_far.iter().any(|w| &w.var == var) {
            let key = (
                set_id.to_owned(),
                "conclusion".to_owned(),
                var.clone(),
                "no_writer",
            );
            if state.seen_uninit.insert(key) {
                let loc = format!("ruleset/{set_id}/conclusion");
                state.uninitialized_reads.push(json!({
                    "code": "uninitialized_read",
                    "certainty": "provable",
                    "variable": var,
                    "ruleset": set_id,
                    "location": loc,
                    "reason": format!("'{var}' is referenced in conclusion of '{set_id}' with no prior writer")
                }));
                warnings.push(json!({
                    "code": "uninitialized_read",
                    "certainty": "provable",
                    "variable": var,
                    "location": loc,
                    "message": format!("Variable '{var}' referenced in conclusion of '{set_id}' is never written.")
                }));
            }
        }
    }
    local_reads_all.extend(conclusion_reads);

    if !dep_edges.is_empty() {
        let mut adj: BTreeMap<String, Vec<&VarDepEdge>> = BTreeMap::new();
        let mut nodes = BTreeSet::new();
        for e in &dep_edges {
            nodes.insert(e.from.clone());
            nodes.insert(e.to.clone());
            adj.entry(e.from.clone()).or_default().push(e);
        }
        // Even with short cycles, dense graphs can have exponentially many paths.
        let mut budget = MAX_CYCLE_EDGES_VISITED;
        let limited = nodes.len() > MAX_CYCLE_NODES;
        let node_list: Vec<String> = nodes.into_iter().take(MAX_CYCLE_NODES).collect();
        let mut stack: Vec<String> = Vec::new();
        let mut edge_stack: Vec<&VarDepEdge> = Vec::new();
        fn dfs<'a>(
            start: &str,
            cur: &str,
            adj: &BTreeMap<String, Vec<&'a VarDepEdge>>,
            stack: &mut Vec<String>,
            edge_stack: &mut Vec<&'a VarDepEdge>,
            out: &mut Vec<(Vec<String>, Vec<&'a VarDepEdge>)>,
            budget: &mut usize,
        ) {
            if let Some(edges) = adj.get(cur) {
                for e in edges {
                    if *budget == 0 {
                        return;
                    }
                    *budget -= 1;
                    // Only the smallest node of a cycle needs to start a search.
                    if e.to.as_str() < start {
                        continue;
                    }
                    if e.to == start && stack.len() >= 2 {
                        let mut cyc = stack.clone();
                        cyc.push(start.to_owned());
                        let mut es = edge_stack.clone();
                        es.push(e);
                        out.push((cyc, es));
                    } else if !stack.contains(&e.to) && stack.len() < 8 {
                        stack.push(e.to.clone());
                        edge_stack.push(e);
                        dfs(start, &e.to, adj, stack, edge_stack, out, budget);
                        edge_stack.pop();
                        stack.pop();
                    }
                }
            }
        }
        let mut found = Vec::new();
        for start in &node_list {
            stack.clear();
            edge_stack.clear();
            stack.push(start.clone());
            dfs(
                start,
                start,
                &adj,
                &mut stack,
                &mut edge_stack,
                &mut found,
                &mut budget,
            );
        }
        if limited || budget == 0 {
            warnings.push(json!({
                "code": "cycle_analysis_limited", "certainty": "uncertain",
                "location": format!("ruleset/{set_id}"),
                "message": format!("Variable cycle search limit reached in '{set_id}'. Results may be incomplete.")
            }));
        }
        for (cyc_nodes, cyc_edges) in found {
            let guards = Formula::All(cyc_edges.iter().map(|e| e.guard.clone()).collect());
            let certainty = match is_unsatisfiable(p, &guards) {
                Tri::True => continue,
                Tri::Unknown => "uncertain",
                Tri::False => "provable",
            };
            let all_externally_initialized = cyc_edges.iter().all(|e| {
                let cyc_rule_set: BTreeSet<&str> =
                    cyc_edges.iter().map(|x| x.rule_id.as_str()).collect();
                local_writes.iter().chain(prior_writes.iter()).any(|w| {
                    w.var == e.from
                        && w.order_idx < e.order_idx
                        && w.rule_id
                            .as_deref()
                            .is_none_or(|rid| !cyc_rule_set.contains(rid))
                })
            });
            if all_externally_initialized && mode == "ALL" {
                continue;
            }
            let mut canonical: Vec<String> = cyc_nodes[..cyc_nodes.len() - 1].to_vec();
            canonical.sort();
            let key = (set_id.to_owned(), canonical);
            if state.seen_cycle.insert(key) {
                let loc = format!("ruleset/{set_id}");
                state.cycles.push(json!({
                    "code": "cyclic_dependency",
                    "certainty": certainty,
                    "ruleset": set_id,
                    "variables": cyc_nodes,
                    "rules": cyc_edges.iter().map(|e| e.rule_id.as_str()).collect::<Vec<_>>(),
                    "location": loc,
                    "reason": format!("mutual variable dependency cycle: {}", cyc_nodes.join(" -> "))
                }));
                if certainty == "provable" {
                    warnings.push(json!({
                        "code": "cyclic_dependency",
                        "certainty": "provable",
                        "location": loc,
                        "message": format!("Cyclic variable dependency in '{set_id}': {}.", cyc_nodes.join(" -> "))
                    }));
                }
            }
        }
    }

    (local_writes, uncond_vars, local_reads_all)
}

pub(crate) fn analyze_dataflow(policy: &Policy, warnings: &mut Vec<Value>) -> Value {
    let p = &policy.0;
    let mut state = DataflowState {
        uninitialized_reads: Vec::new(),
        dead_writes: Vec::new(),
        overwrites: Vec::new(),
        cycles: Vec::new(),
        seen_uninit: BTreeSet::new(),
        seen_overwrite: BTreeSet::new(),
        seen_cycle: BTreeSet::new(),
        seen_dead: BTreeSet::new(),
    };

    let scope_vars = |pipe_id: &str, step_id: &str| -> BTreeSet<String> {
        p.step_scopes
            .get(pipe_id)
            .and_then(|m| m.get(step_id))
            .map(|set| {
                set.iter()
                    .filter(|s| s.starts_with("vars."))
                    .map(|s| {
                        let rest = s.strip_prefix("vars.").unwrap();
                        format!("vars.{}", rest.split_once('.').map_or(rest, |(h, _)| h))
                    })
                    .collect()
            })
            .unwrap_or_default()
    };

    let mut visited_rulesets = BTreeSet::new();
    for (pipe_id, pipe) in policy.resources("pipeline") {
        let steps = items(&pipe["step"]);
        let order: Vec<usize> = p
            .steps
            .get(pipe_id)
            .map(|plan| plan.order.clone())
            .unwrap_or_else(|| (0..steps.len()).collect());

        let mut decision_reads = BTreeSet::new();
        let mut decision_unguarded = BTreeSet::new();
        for row in items(&pipe["decision"]) {
            let mut r_ex = BTreeSet::new();
            when_var_reads_with_guard(
                p,
                &row["when"],
                &BTreeSet::new(),
                &mut decision_reads,
                &mut decision_unguarded,
                &mut r_ex,
            );
            for (_, v) in pairs(&row["results"]["set"]) {
                value_var_reads(p, v, &r_ex, &mut decision_reads, &mut decision_unguarded);
            }
            for act in items(&row["results"]["actions"]) {
                for (_, v) in pairs(&act["params"]) {
                    value_var_reads(p, v, &r_ex, &mut decision_reads, &mut decision_unguarded);
                }
            }
        }

        let mut step_reads: Vec<BTreeSet<String>> = vec![BTreeSet::new(); steps.len()];
        for &si in &order {
            let Some(step) = steps.get(si) else { continue };
            let mut reads = BTreeSet::new();
            let mut u = BTreeSet::new();
            let mut ex = BTreeSet::new();
            when_var_reads_with_guard(
                p,
                &step["when"],
                &BTreeSet::new(),
                &mut reads,
                &mut u,
                &mut ex,
            );
            value_var_reads(p, &step["params"], &ex, &mut reads, &mut u);
            value_var_reads(p, &step["value"], &ex, &mut reads, &mut u);
            for route in items(&step["route"]) {
                when_var_reads_with_guard(
                    p,
                    &route["when"],
                    &BTreeSet::new(),
                    &mut reads,
                    &mut u,
                    &mut ex,
                );
            }
            for member in items(&step["parallel"]) {
                let mut mex = BTreeSet::new();
                when_var_reads_with_guard(
                    p,
                    &member["when"],
                    &BTreeSet::new(),
                    &mut reads,
                    &mut u,
                    &mut mex,
                );
                value_var_reads(p, &member["params"], &mex, &mut reads, &mut u);
                value_var_reads(p, &member["value"], &mex, &mut reads, &mut u);
            }
            if let Some(rs_id) = step["ruleset"].as_str() {
                if let Some(rs) = policy.definition("ruleset", rs_id) {
                    for rname in items(&rs["rules"]).iter().map(text) {
                        if let Some(r) = policy.definition("rule", rname) {
                            reads.extend(rule_all_var_reads(p, r));
                        }
                    }
                    for row in items(&rs["conclusion"]) {
                        when_var_reads_with_guard(
                            p,
                            &row["when"],
                            &BTreeSet::new(),
                            &mut reads,
                            &mut u,
                            &mut ex,
                        );
                    }
                }
            }
            if let Some(rid) = step["rule"].as_str() {
                if let Some(r) = policy.definition("rule", rid) {
                    reads.extend(rule_all_var_reads(p, r));
                }
            }
            step_reads[si] = reads;
        }

        let mut pipe_writes: Vec<WriteSite> = Vec::new();
        let mut pipe_uncond: BTreeSet<String> = BTreeSet::new();
        for (pos, &si) in order.iter().enumerate() {
            let Some(step) = steps.get(si) else { continue };
            let step_id = text(&step["id"]);
            let scoped = scope_vars(pipe_id, step_id);
            let mut effective_uncond = pipe_uncond.clone();
            effective_uncond.extend(scoped);

            let mut downstream = decision_reads.clone();
            for &next_si in &order[pos + 1..] {
                downstream.extend(step_reads[next_si].iter().cloned());
            }

            if let Some(rs_id) = step["ruleset"].as_str() {
                visited_rulesets.insert(rs_id.to_owned());
                if let Some(rs) = policy.definition("ruleset", rs_id) {
                    let (w, u, _) = analyze_ruleset_dataflow(
                        policy,
                        rs_id,
                        rs,
                        &pipe_writes,
                        &effective_uncond,
                        &downstream,
                        Some(pipe_id),
                        &mut state,
                        warnings,
                    );
                    pipe_writes.extend(w);
                    pipe_uncond.extend(u);
                }
            } else if let Some(out_var) = step["output"].as_str().filter(|s| s.starts_with("vars."))
            {
                let ws = WriteSite {
                    var: out_var.to_owned(),
                    rule_id: None,
                    ruleset: None,
                    order_idx: pos,
                    guard: compile_when(p, &step["when"]),
                };
                if matches!(ws.guard, Formula::True) {
                    pipe_uncond.insert(out_var.to_owned());
                }
                pipe_writes.push(ws);
            } else if let Some(rid) = step["rule"].as_str() {
                if let Some(rule) = policy.definition("rule", rid) {
                    let rf = compile_when(p, &rule["when"]);
                    for (k, _) in pairs(&rule["set"]) {
                        if k.starts_with("vars.") {
                            let ws = WriteSite {
                                var: k.clone(),
                                rule_id: Some(rid.to_owned()),
                                ruleset: None,
                                order_idx: pos,
                                guard: rf.clone(),
                            };
                            if matches!(rf, Formula::True) {
                                pipe_uncond.insert(k.clone());
                            }
                            pipe_writes.push(ws);
                        }
                    }
                }
            }
        }

        for var in &decision_unguarded {
            if !pipe_writes.iter().any(|w| &w.var == var) {
                let key = (
                    pipe_id.clone(),
                    "decision".to_owned(),
                    var.clone(),
                    "no_writer",
                );
                if state.seen_uninit.insert(key) {
                    let loc = format!("pipeline/{pipe_id}/decision");
                    state.uninitialized_reads.push(json!({
                        "code": "uninitialized_read",
                        "certainty": "provable",
                        "variable": var,
                        "pipeline": pipe_id,
                        "location": loc,
                        "reason": format!("'{var}' is read in pipeline '{pipe_id}' decision with no prior writer")
                    }));
                    warnings.push(json!({
                        "code": "uninitialized_read",
                        "certainty": "provable",
                        "variable": var,
                        "location": loc,
                        "message": format!("Variable '{var}' read in pipeline '{pipe_id}' decision is never written.")
                    }));
                }
            }
        }
    }

    for (rs_id, rs) in policy.resources("ruleset") {
        if !visited_rulesets.contains(rs_id) {
            analyze_ruleset_dataflow(
                policy,
                rs_id,
                rs,
                &[],
                &BTreeSet::new(),
                &BTreeSet::new(),
                None,
                &mut state,
                warnings,
            );
        }
    }

    json!({
        "uninitialized_reads": state.uninitialized_reads,
        "dead_writes": state.dead_writes,
        "overwrites": state.overwrites,
        "cycles": state.cycles,
        "summary": {
            "uninitialized_reads": state.uninitialized_reads.len(),
            "dead_writes": state.dead_writes.len(),
            "overwrites": state.overwrites.len(),
            "cycles": state.cycles.len(),
            "total": state.uninitialized_reads.len() + state.dead_writes.len() + state.overwrites.len() + state.cycles.len()
        }
    })
}

// ---------------------------------------------------------------------------
// 3. DNF clause solver & schema synthesis
// ---------------------------------------------------------------------------

pub(crate) fn set_nested(root: &mut Value, path: &[String], value: Value) {
    if path.is_empty() {
        return;
    }
    if !root.is_object() {
        *root = json!({});
    }
    if path.len() == 1 {
        root.as_object_mut().unwrap().insert(path[0].clone(), value);
        return;
    }
    let entry = root
        .as_object_mut()
        .unwrap()
        .entry(path[0].clone())
        .or_insert_with(|| json!({}));
    set_nested(entry, &path[1..], value);
}

pub(crate) fn remove_nested(root: &mut Value, path: &[String]) {
    if path.is_empty() {
        return;
    }
    let Some(map) = root.as_object_mut() else {
        return;
    };
    if path.len() == 1 {
        map.remove(&path[0]);
    } else if let Some(child) = map.get_mut(&path[0]) {
        remove_nested(child, &path[1..]);
    }
}

pub(crate) fn synthesize_base_facts(p: &Program) -> Value {
    fn build(fields: &Value) -> Value {
        let mut out = serde_json::Map::new();
        for (name, def) in pairs(fields) {
            if def["required"] != true {
                continue;
            }
            let val = match def["type"].as_str() {
                Some("INTEGER") => json!(0),
                Some("NUMBER") => json!(0.0),
                Some("BOOLEAN") => json!(false),
                Some("STRING") => json!(""),
                Some("OBJECT") => build(&def["fields"]),
                Some("ARRAY") => json!([]),
                _ => json!(null),
            };
            out.insert(name.clone(), val);
        }
        Value::Object(out)
    }
    build(&p.input["fields"])
}

fn collect_literals_from_expr(expr: &E, out: &mut BTreeMap<String, Vec<Value>>) {
    match expr {
        E::Binary(l, op, r) => {
            let pair = match (l.as_ref(), r.as_ref()) {
                (E::FieldAccess(parts), lit) if parts.len() >= 2 && parts[0] == "facts" => {
                    Some((parts.join("."), lit))
                }
                (lit, E::FieldAccess(parts)) if parts.len() >= 2 && parts[0] == "facts" => {
                    Some((parts.join("."), lit))
                }
                _ => None,
            };
            if let Some((path, lit)) = pair {
                if matches!(op, codel_lang::Operator::In | codel_lang::Operator::NotIn) {
                    if let E::Literal(Value::Array(arr)) = lit {
                        for item in arr {
                            let entry = out.entry(path.clone()).or_default();
                            if !entry.contains(item) {
                                entry.push(item.clone());
                            }
                        }
                    }
                } else if let E::Literal(v) = lit {
                    if v.is_string() || v.is_number() || v.is_boolean() {
                        let entry = out.entry(path).or_default();
                        if !entry.contains(v) {
                            entry.push(v.clone());
                        }
                    }
                }
            }
            collect_literals_from_expr(l, out);
            collect_literals_from_expr(r, out);
        }
        E::Unary(_, inner) => collect_literals_from_expr(inner, out),
        E::Call(_, args) => {
            for arg in args {
                collect_literals_from_expr(arg, out);
            }
        }
        _ => {}
    }
}

pub(crate) fn collect_policy_literals(p: &Program) -> BTreeMap<String, Vec<Value>> {
    let mut out = BTreeMap::new();
    for expr in p.expressions.values() {
        collect_literals_from_expr(expr, &mut out);
    }
    out
}

fn pick_numeric_value(dom: &NumericDomain, is_int: bool) -> Option<Value> {
    if dom.is_empty() {
        return None;
    }
    let mut candidates = Vec::new();
    if let Some(allowed) = &dom.allowed {
        // Prefer exact boundary values (matching lo/hi) first so threshold
        // intersections pick the sharpest boundary witness deterministically.
        let mut exact_bounds = Vec::new();
        let mut others = Vec::new();
        for &v in allowed {
            let on_bound =
                dom.lo.is_some_and(|(lo, _)| lo == v) || dom.hi.is_some_and(|(hi, _)| hi == v);
            if on_bound {
                exact_bounds.push(v);
            } else {
                others.push(v);
            }
        }
        candidates.extend(exact_bounds);
        candidates.extend(others);
    } else {
        if let Some((lo, inc)) = dom.lo {
            let v = if inc {
                lo.0
            } else if is_int {
                lo.0.floor() + 1.0
            } else {
                lo.0 + 0.01
            };
            if let Some(n) = OrdNum::new(v) {
                candidates.push(n);
            }
        }
        if let Some((hi, inc)) = dom.hi {
            let v = if inc {
                hi.0
            } else if is_int {
                hi.0.ceil() - 1.0
            } else {
                hi.0 - 0.01
            };
            if let Some(n) = OrdNum::new(v) {
                candidates.push(n);
            }
        }
        if let (Some((lo, _)), Some((hi, _))) = (dom.lo, dom.hi) {
            let mid = (lo.0 + hi.0) / 2.0;
            let mv = if is_int {
                mid.round()
            } else {
                (mid * 100.0).round() / 100.0
            };
            if let Some(n) = OrdNum::new(mv) {
                candidates.push(n);
            }
            if is_int {
                let start = lo.0.ceil() as i64;
                let end = hi.0.floor() as i64;
                for i in start..=end.min(start + 64) {
                    if let Some(n) = OrdNum::new(i as f64) {
                        candidates.push(n);
                    }
                }
            }
        }
        // Fallback generic integers
        for i in [0.0, 1.0, 2.0, -1.0, 10.0, 100.0] {
            if let Some(n) = OrdNum::new(i) {
                candidates.push(n);
            }
        }
        // Offset above excluded values if unbounded
        if dom.lo.is_none() && dom.hi.is_none() {
            if let Some(max_ex) = dom.excluded.iter().next_back() {
                if let Some(n) = OrdNum::new(max_ex.0.floor() + 1.0) {
                    candidates.push(n);
                }
            }
        }
    }
    candidates.into_iter().find(|&n| dom.allows(n)).map(fmt_num)
}

pub(crate) fn solve_clause(
    p: &Program,
    clause: &[Atom],
    seed: &Value,
    policy_literals: &BTreeMap<String, Vec<Value>>,
) -> Option<Value> {
    let dom = ClauseDomain::from_atoms(p, clause);
    if dom.contradiction {
        return None;
    }
    let mut req = seed.clone();
    if !req.is_object() {
        req = synthesize_base_facts(p);
    }

    // Check non-facts atoms: we can only satisfy facts.* directly
    for (path, val) in &dom.exists {
        if let Some(rest) = path.strip_prefix("facts.") {
            let parts: Vec<String> = rest.split('.').map(str::to_owned).collect();
            if !*val {
                if is_required_path(p, path) {
                    return None;
                }
                remove_nested(&mut req, &parts);
            }
        } else if !*val {
            return None;
        }
    }
    for (path, is_null) in &dom.is_null {
        if let Some(rest) = path.strip_prefix("facts.") {
            let parts: Vec<String> = rest.split('.').map(str::to_owned).collect();
            if *is_null {
                if is_required_path(p, path) {
                    return None;
                }
                set_nested(&mut req, &parts, Value::Null);
            }
        }
    }
    for (path, ndom) in &dom.numeric {
        let rest = path.strip_prefix("facts.")?;
        let is_int = is_integer_path(p, path);
        let val = pick_numeric_value(ndom, is_int)?;
        let parts: Vec<String> = rest.split('.').map(str::to_owned).collect();
        set_nested(&mut req, &parts, val);
    }
    for (path, sdom) in &dom.scalar {
        let rest = path.strip_prefix("facts.")?;
        let val = if let Some(allowed) = &sdom.allowed {
            let live = allowed.iter().find(|v| sdom.allows(v))?;
            match live {
                ScalarVal::Str(s) => json!(s),
                ScalarVal::Bool(b) => json!(b),
            }
        } else if sdom.is_bool {
            if sdom.allows(&ScalarVal::Bool(true)) {
                json!(true)
            } else if sdom.allows(&ScalarVal::Bool(false)) {
                json!(false)
            } else {
                return None;
            }
        } else {
            // Pick a known policy literal that is allowed, or fall back to "OTHER"
            let picked = policy_literals
                .get(path)
                .into_iter()
                .flatten()
                .find_map(|v| {
                    ScalarVal::from_json(v)
                        .filter(|sv| sdom.allows(sv))
                        .map(|_| v.clone())
                });
            picked.unwrap_or_else(|| {
                for cand in ["OTHER", "Z", "UNKNOWN", "X"] {
                    if sdom.allows(&ScalarVal::Str(cand.to_owned())) {
                        return json!(cand);
                    }
                }
                json!("OTHER_VALUE")
            })
        };
        let parts: Vec<String> = rest.split('.').map(str::to_owned).collect();
        set_nested(&mut req, &parts, val);
    }
    Some(req)
}

/// Replace `exists(vars.V)` (and `!exists(vars.V)`) with writer rules' `when` formulas
/// so branch solver can synthesize pure `facts.*` inputs.
pub(crate) fn expand_var_condition(policy: &Policy, formula: &Formula) -> Vec<Formula> {
    let p = &policy.0;
    let mut writers_by_var: BTreeMap<String, Vec<Formula>> = BTreeMap::new();
    for (_, rule) in policy.resources("rule") {
        let rf = compile_when(p, &rule["when"]);
        for (k, _) in pairs(&rule["set"]) {
            if k.starts_with("vars.") {
                writers_by_var
                    .entry(k.clone())
                    .or_default()
                    .push(rf.clone());
            }
        }
    }

    fn expand_one(f: &Formula, writers: &BTreeMap<String, Vec<Formula>>, depth: usize) -> Formula {
        if depth == 0 {
            return f.clone();
        }
        match f {
            Formula::Atom(Atom::Exists { path, positive }) if path.starts_with("vars.") => {
                if let Some(ws) = writers.get(path) {
                    let any_writer = match ws.len() {
                        0 => Formula::False,
                        1 => ws[0].clone(),
                        _ => Formula::Any(ws.clone()),
                    };
                    if *positive {
                        any_writer
                    } else {
                        Formula::Not(Box::new(any_writer))
                    }
                } else if *positive {
                    Formula::False
                } else {
                    Formula::True
                }
            }
            Formula::Not(inner) => Formula::Not(Box::new(expand_one(inner, writers, depth))),
            Formula::All(fs) => Formula::All(
                fs.iter()
                    .map(|x| expand_one(x, writers, depth - 1))
                    .collect(),
            ),
            Formula::Any(fs) => Formula::Any(
                fs.iter()
                    .map(|x| expand_one(x, writers, depth - 1))
                    .collect(),
            ),
            other => other.clone(),
        }
    }

    let expanded = expand_one(formula, &writers_by_var, 4);
    if let Formula::Any(branches) = expanded {
        branches
    } else {
        vec![expanded]
    }
}

pub(crate) fn solve_formula_candidates(
    policy: &Policy,
    formula: &Formula,
    seed: &Value,
    policy_literals: &BTreeMap<String, Vec<Value>>,
    max_per_formula: usize,
) -> Vec<Value> {
    let p = &policy.0;
    let mut out = Vec::new();
    for branch in expand_var_condition(policy, formula) {
        let Some(clauses) = to_dnf(&branch, false) else {
            continue;
        };
        for clause in clauses {
            if let Some(req) = solve_clause(p, &clause, seed, policy_literals) {
                out.push(req);
                if out.len() >= max_per_formula {
                    return out;
                }
            }
        }
    }
    out
}

/// Extract missing/null candidates for optional schema fields referenced in conditions.
pub(crate) fn extract_missing_or_null_candidates(
    p: &Program,
    seed: &Value,
) -> Vec<(String, Value, &'static str)> {
    let mut out = Vec::new();
    if let Some(obj) = seed.as_object() {
        for (field, def) in pairs(&p.input["fields"]) {
            if def["required"] == true || !obj.contains_key(field) {
                continue;
            }
            let mut missing = obj.clone();
            missing.remove(field);
            out.push((
                format!("facts.{field}"),
                Value::Object(missing),
                "missing_optional_field",
            ));
            let mut nulled = obj.clone();
            nulled.insert(field.clone(), Value::Null);
            out.push((
                format!("facts.{field}"),
                Value::Object(nulled),
                "null_optional_field",
            ));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 4. Executable counterexample generation
// ---------------------------------------------------------------------------

fn changed_fields_diff(before: &Value, after: &Value) -> (Vec<&'static str>, Vec<String>) {
    crate::backtest::changed_fields(before, after)
}

// The same Rule can be called in different steps and rulesets. Pair only
// committed writes from the same invocation, before its conclusion row.
fn conflicting_assignments(trace: &[Value], conflict: &Value) -> bool {
    let rules = items(&conflict["rules"]);
    let mut first: Option<&Value> = None;
    let mut current = None;
    for event in trace {
        if matches!(text(&event["event"]), "row" | "step" | "skipped") {
            first = None;
            current = None;
            continue;
        }
        if items(&event["path"]).last() != Some(&conflict["ruleset"]) {
            continue;
        }
        let data = &event["data"];
        match text(&event["event"]) {
            "rule" => current = (data["matched"] == true).then_some(&data["id"]),
            "assigned" if current == rules.first() => first = Some(data),
            "assigned" if current == rules.get(1) => {
                if let Some(before) = first {
                    if items(&conflict["writes"]).iter().any(|k| {
                        let name = text(k);
                        before
                            .get(name)
                            .zip(data.get(name))
                            .is_some_and(|(x, y)| !crate::same_value(x, y))
                    }) {
                        return true;
                    }
                }
            }
            _ => {}
        }
    }
    false
}

// Successful execution alone does not establish that the request reached
// the reported row or ruleset (e.g. another pipeline handled the request).
fn selected_row(trace: &[Value], at: &str, index: usize) -> bool {
    let parts: Vec<_> = at.split('/').collect();
    let target = match parts.as_slice() {
        ["registry"] => format!("registry/{index}"),
        ["pipeline", id, "decision"] | ["ruleset", id, "conclusion"] | ["table", id, "rows"] => {
            format!("row/{id}/{index}")
        }
        ["pipeline", id, step] => format!("route/{id}/{step}/{index}"),
        _ => return false,
    };
    crate::coverage::path(trace).contains(&target)
}

fn observed_gap(trace: &[Value], at: &str) -> bool {
    let Some((id, var)) = at.strip_prefix("ruleset/").and_then(|r| r.split_once('/')) else {
        return false;
    };
    if !var.starts_with("vars.") {
        return false;
    }
    let mut reached = false;
    for event in trace {
        if items(&event["path"]).last().map(text) != Some(id) {
            continue;
        }
        match text(&event["event"]) {
            "rule" => reached = true,
            "assigned" if event["data"].get(var).is_some() => return false,
            _ => {}
        }
    }
    reached
}

fn canonical(v: &Value) -> String {
    match v {
        Value::Object(map) => {
            let mut sorted = BTreeMap::new();
            for (k, val) in map {
                sorted.insert(k, canonical(val));
            }
            let inner: Vec<String> = sorted
                .into_iter()
                .map(|(k, val)| format!("{}:{val}", serde_json::to_string(k).unwrap()))
                .collect();
            format!("{{{}}}", inner.join(","))
        }
        Value::Array(arr) => {
            let inner: Vec<String> = arr.iter().map(canonical).collect();
            format!("[{}]", inner.join(","))
        }
        _ => v.to_string(),
    }
}

pub(crate) fn generate_counterexamples(
    base: &Policy,
    candidate: Option<&Policy>,
    seed: Option<&Value>,
    constraints: Option<&Value>,
    as_of: i64,
    limit: usize,
) -> Result<Value> {
    if seed.is_some_and(|s| !s.is_object()) {
        return Err(crate::err("E_INPUT_SCHEMA", "expected a request object"));
    }
    let base_seed = seed.cloned().unwrap_or_else(|| {
        let defaults = synthesize_base_facts(&base.0);
        // A synthetic request has to route through the registry first.
        let constants = collect_policy_literals(&base.0);
        base.registry()
            .iter()
            .find_map(|row| {
                let f = compile_when(&base.0, &row["when"]);
                solve_formula_candidates(base, &f, &defaults, &constants, 1).pop()
            })
            .unwrap_or(defaults)
    });
    let mut literals = collect_policy_literals(&base.0);
    if let Some(cand) = candidate {
        for (k, vs) in collect_policy_literals(&cand.0) {
            let entry = literals.entry(k).or_default();
            for v in vs {
                if !entry.contains(&v) {
                    entry.push(v);
                }
            }
        }
    }

    let can_exec_base = !base.needs_resources();
    let can_exec_cand = candidate.is_some_and(|c| !c.needs_resources());
    let mut counterexamples: Vec<Value> = Vec::new();
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();

    let push_item = |counterexamples: &mut Vec<Value>,
                     seen: &mut BTreeSet<(String, String)>,
                     item: Value,
                     tag: String,
                     req: &Value| {
        if counterexamples.len() >= limit {
            return;
        }
        if seen.insert((tag, canonical(req))) {
            counterexamples.push(item);
        }
    };

    // (a) Conflict counterexamples
    let check_conflicts_for =
        |policy: &Policy,
         origin: &str,
         can_exec: bool,
         counterexamples: &mut Vec<Value>,
         seen: &mut BTreeSet<(String, String)>| {
            let analysis = policy.static_analysis();
            for conflict in items(&analysis["conflicts"]) {
                if counterexamples.len() >= limit {
                    break;
                }
                let code = text(&conflict["code"]);
                let rules: Vec<&str> = items(&conflict["rules"]).iter().map(text).collect();
                if code == "rule_write_conflict" && rules.len() == 2 {
                    let (Some(r1), Some(r2)) = (
                        policy.definition("rule", rules[0]),
                        policy.definition("rule", rules[1]),
                    ) else {
                        continue;
                    };
                    let joint = Formula::All(vec![
                        compile_when(&policy.0, &r1["when"]),
                        compile_when(&policy.0, &r2["when"]),
                    ]);
                    let mut witnesses =
                        solve_formula_candidates(policy, &joint, &base_seed, &literals, 4);
                    // Equality may hold exactly at the boundary but not inside the overlap.
                    witnesses.push(base_seed.clone());
                    for operand in [r1, r2] {
                        for req in solve_formula_candidates(
                            policy,
                            &compile_when(&policy.0, &operand["when"]),
                            &base_seed,
                            &literals,
                            4,
                        ) {
                            witnesses.push(req);
                        }
                    }
                    for req in witnesses {
                        if can_exec {
                            let rec = policy.record(req.clone(), as_of, &Unbound);
                            if let Ok(dec) = rec.result {
                                if conflicting_assignments(&rec.trace, conflict) {
                                    push_item(
                                        counterexamples,
                                        seen,
                                        json!({
                                            "kind": "conflict",
                                            "code": code,
                                            "origin": origin,
                                            "certainty": conflict["certainty"],
                                            "classification": conflict["classification"],
                                            "ruleset": conflict["ruleset"],
                                            "rules": conflict["rules"],
                                            "writes": conflict["writes"],
                                            "request": req,
                                            "baseline_decision": dec,
                                            "verified": true,
                                            "verification_status": "verified",
                                            "reason": conflict["reason"]
                                        }),
                                        format!("conflict:{origin}:{}:{}", rules[0], rules[1]),
                                        &req,
                                    );
                                    break;
                                }
                            }
                        } else {
                            push_item(
                                counterexamples,
                                seen,
                                json!({
                                    "kind": "conflict",
                                    "code": code,
                                    "origin": origin,
                                    "certainty": conflict["certainty"],
                                    "classification": conflict["classification"],
                                    "ruleset": conflict["ruleset"],
                                    "rules": conflict["rules"],
                                    "writes": conflict["writes"],
                                    "request": req,
                                    "verified": false,
                                    "verification_status": "requires_resources",
                                    "reason": conflict["reason"]
                                }),
                                format!("conflict:{origin}:{}:{}", rules[0], rules[1]),
                                &req,
                            );
                            break;
                        }
                    }
                } else if code == "row_shadow_conflict" {
                    let at = text(&conflict["at"]);
                    let Some(idx) = conflict["index"].as_u64().map(|n| n as usize) else {
                        continue;
                    };
                    if conflict["classification"] != "provable_conflict" {
                        continue;
                    }
                    let Some(earlier) = conflict["rows"][0].as_u64() else {
                        continue;
                    };
                    let rows = if at == "registry" {
                        Some(policy.registry())
                    } else if let Some(rest) = at.strip_prefix("pipeline/") {
                        rest.split_once('/').and_then(|(pid, tail)| {
                            let pipe = policy.definition("pipeline", pid)?;
                            if tail == "decision" {
                                Some(items(&pipe["decision"]))
                            } else {
                                items(&pipe["step"])
                                    .iter()
                                    .find(|s| s["id"] == tail)
                                    .map(|s| items(&s["route"]))
                            }
                        })
                    } else if let Some(rest) = at.strip_prefix("ruleset/") {
                        rest.strip_suffix("/conclusion")
                            .and_then(|id| policy.definition("ruleset", id))
                            .map(|s| items(&s["conclusion"]))
                    } else if let Some(id) = at
                        .strip_prefix("table/")
                        .and_then(|r| r.strip_suffix("/rows"))
                    {
                        policy.table_rows(id)
                    } else {
                        None
                    };
                    let Some(rows) = rows else { continue };
                    let Some(row) = rows.get(idx) else { continue };
                    let f = compile_when(&policy.0, &row["when"]);
                    for req in solve_formula_candidates(policy, &f, &base_seed, &literals, 2) {
                        if can_exec {
                            let rec = policy.record(req.clone(), as_of, &Unbound);
                            if let Ok(dec) = rec.result {
                                if !selected_row(&rec.trace, at, earlier as usize) {
                                    continue;
                                }
                                push_item(
                                    counterexamples,
                                    seen,
                                    json!({
                                        "kind": "conflict",
                                        "code": code,
                                        "origin": origin,
                                        "certainty": conflict["certainty"],
                                        "classification": conflict["classification"],
                                        "at": at,
                                        "index": idx,
                                        "rows": conflict["rows"],
                                        "request": req,
                                        "baseline_decision": dec,
                                        "verified": true,
                                        "verification_status": "verified",
                                        "reason": conflict["reason"]
                                    }),
                                    format!("shadow:{origin}:{at}:{idx}"),
                                    &req,
                                );
                                break;
                            }
                        } else {
                            push_item(
                                counterexamples,
                                seen,
                                json!({
                                    "kind": "conflict",
                                    "code": code,
                                    "origin": origin,
                                    "certainty": conflict["certainty"],
                                    "classification": conflict["classification"],
                                    "at": at,
                                    "index": idx,
                                    "rows": conflict["rows"],
                                    "request": req,
                                    "verified": false,
                                    "verification_status": "requires_resources",
                                    "reason": conflict["reason"]
                                }),
                                format!("shadow:{origin}:{at}:{idx}"),
                                &req,
                            );
                            break;
                        }
                    }
                }
            }
        };

    check_conflicts_for(
        base,
        "baseline",
        can_exec_base,
        &mut counterexamples,
        &mut seen,
    );
    if let Some(cand) = candidate {
        check_conflicts_for(
            cand,
            "candidate",
            can_exec_cand,
            &mut counterexamples,
            &mut seen,
        );
    }

    // (b) Constraint violation counterexamples (explicit assertions + structural gap witnesses)
    if let Some(raw) = constraints {
        let assertions = raw
            .as_array()
            .or_else(|| raw["assertions"].as_array())
            .filter(|v| !v.is_empty())
            .ok_or_else(|| crate::err("E_FIXTURE", "expected non-empty assertions"))?;
        let target_policy = candidate.unwrap_or(base);
        let can_exec = !target_policy.needs_resources();
        let probes = if can_exec {
            target_policy.generate_boundary_cases(None, &base_seed, &[], 16, true)?
        } else {
            Value::Null
        };
        let mut ids = BTreeSet::new();
        for a in assertions {
            let id = a["id"].as_str().unwrap_or("assertion");
            if !ids.insert(id) {
                return Err(crate::err("E_FIXTURE", "duplicate assertion id"));
            }
            let (guard, assertion) = crate::verify::prepare_constraint(target_policy, a)?;
            if counterexamples.len() >= limit || !can_exec {
                continue;
            }
            // Guards may not appear in any expression of the target policy.
            let when_f = guard
                .as_ref()
                .map_or(Formula::True, |g| compile_when(&g.0, &a["when"]));
            let mut candidates_reqs = vec![base_seed.clone()];
            candidates_reqs.extend(solve_formula_candidates(
                target_policy,
                &when_f,
                &base_seed,
                &literals,
                6,
            ));
            candidates_reqs.extend(items(&probes["cases"]).iter().map(|c| c["request"].clone()));
            for req in candidates_reqs {
                // Missing or mistyped inputs are useful negative tests, but can
                // never constitute evidence of a successful decision.
                let rec = target_policy.record(req.clone(), as_of, &Unbound);
                if let Ok(dec) = &rec.result {
                    if let Some(g) = &guard {
                        if g.execute(req.clone(), as_of, &Unbound)?["outcome"] != "APPROVE" {
                            continue;
                        }
                    }
                    if let Some(violated) = assertion.failure(target_policy, dec, &rec) {
                        push_item(
                            &mut counterexamples,
                            &mut seen,
                            json!({
                                "kind": "constraint_violation",
                                "code": "assertion_violated",
                                "assertion_id": id,
                                "violated_field": violated,
                                "request": req,
                                "actual_decision": dec,
                                "verified": true,
                                "verification_status": "verified",
                                "reason": format!("assertion '{id}' violated on field '{violated}'")
                            }),
                            format!("constraint:{id}:{violated}"),
                            &req,
                        );
                        break;
                    }
                }
            }
        }
    }

    // Structural gap witnesses (verified offline)
    if can_exec_base {
        let base_analysis = base.static_analysis();
        for gap in items(&base_analysis["gaps"]) {
            if counterexamples.len() >= limit {
                break;
            }
            if gap["certainty"] != "provable" {
                continue;
            }
            let Some(field) = gap["field"].as_str() else {
                continue;
            };
            let Some(rest) = field.strip_prefix("facts.") else {
                continue;
            };
            let Some(val) = gap.get("sample_value").cloned() else {
                continue;
            };
            let mut req = base_seed.clone();
            let parts: Vec<String> = rest.split('.').map(str::to_owned).collect();
            set_nested(&mut req, &parts, val);
            let rec = base.record(req.clone(), as_of, &Unbound);
            if let Ok(dec) = rec.result {
                if !observed_gap(&rec.trace, text(&gap["at"])) {
                    continue;
                }
                push_item(
                    &mut counterexamples,
                    &mut seen,
                    json!({
                        "kind": "constraint_violation",
                        "code": gap["code"],
                        "origin": "baseline",
                        "at": gap["at"],
                        "field": field,
                        "request": req,
                        "baseline_decision": dec,
                        "verified": true,
                        "verification_status": "verified",
                        "reason": gap["reason"]
                    }),
                    format!("gap:{}:{field}", text(&gap["at"])),
                    &req,
                );
            }
        }
    }

    // (c) Behavior change counterexamples (baseline vs candidate)
    if let Some(cand) = candidate {
        let mut probes: Vec<Value> = vec![base_seed.clone()];
        let all_rules: BTreeSet<String> = base
            .resources("rule")
            .chain(cand.resources("rule"))
            .map(|(id, _)| id.clone())
            .collect();
        for rid in all_rules {
            let b_rule = base.definition("rule", &rid);
            let c_rule = cand.definition("rule", &rid);
            if b_rule == c_rule {
                continue;
            }
            match (b_rule, c_rule) {
                (Some(br), Some(cr)) => {
                    let fb = compile_when(&base.0, &br["when"]);
                    let fc = compile_when(&cand.0, &cr["when"]);
                    for f in [
                        fb.clone(),
                        fc.clone(),
                        Formula::All(vec![fb.clone(), Formula::Not(Box::new(fc.clone()))]),
                        Formula::All(vec![fc, Formula::Not(Box::new(fb))]),
                    ] {
                        probes.extend(solve_formula_candidates(base, &f, &base_seed, &literals, 3));
                        probes.extend(solve_formula_candidates(cand, &f, &base_seed, &literals, 3));
                    }
                }
                (Some(br), None) => {
                    let fb = compile_when(&base.0, &br["when"]);
                    probes.extend(solve_formula_candidates(
                        base, &fb, &base_seed, &literals, 3,
                    ));
                }
                (None, Some(cr)) => {
                    let fc = compile_when(&cand.0, &cr["when"]);
                    probes.extend(solve_formula_candidates(
                        cand, &fc, &base_seed, &literals, 3,
                    ));
                }
                (None, None) => {}
            }
        }
        if let Ok(gen) = base.generate_boundary_cases(Some(cand), &base_seed, &[], 24, true) {
            for c in items(&gen["cases"]) {
                probes.push(c["request"].clone());
            }
        }

        let mut seen_probes = BTreeSet::new();
        for req in probes {
            if counterexamples.len() >= limit {
                break;
            }
            if !seen_probes.insert(canonical(&req)) {
                continue;
            }
            if can_exec_base && can_exec_cand {
                let left =
                    base.record_with(req.clone(), as_of, &Unbound, Default::default(), false);
                let right =
                    cand.record_with(req.clone(), as_of, &Unbound, Default::default(), false);
                if let (Ok(a), Ok(b)) = (&left.result, &right.result) {
                    let effects = base.changed_effects(cand, &left, &right);
                    if a != b || !effects.is_empty() {
                        let (fields, outputs) = changed_fields_diff(a, b);
                        push_item(
                            &mut counterexamples,
                            &mut seen,
                            json!({
                                "kind": "behavior_change",
                                "code": "decision_changed",
                                "request": req,
                                "baseline_decision": a,
                                "candidate_decision": b,
                                "changed_fields": fields,
                                "output_fields": outputs,
                                "effects": effects,
                                "verified": true,
                                "verification_status": "verified",
                                "reason": format!("baseline outcome '{}' vs candidate outcome '{}'", text(&a["outcome"]), text(&b["outcome"]))
                            }),
                            "behavior_change".to_owned(),
                            &req,
                        );
                    }
                }
            }
        }
    }

    let verified_count = counterexamples
        .iter()
        .filter(|c| c["verified"] == true)
        .count();
    let mut out = json!({
        "schema_version": 1,
        "revision": base.revision(),
        "as_of": as_of,
        "limit": limit,
        "counterexamples": counterexamples,
        "summary": {
            "total": counterexamples.len(),
            "verified": verified_count,
            "conflicts": counterexamples.iter().filter(|c| c["kind"] == "conflict").count(),
            "constraint_violations": counterexamples.iter().filter(|c| c["kind"] == "constraint_violation").count(),
            "behavior_changes": counterexamples.iter().filter(|c| c["kind"] == "behavior_change").count()
        }
    });
    if let Some(cand) = candidate {
        out["candidate_revision"] = json!(cand.revision());
    }
    if !can_exec_base || (candidate.is_some() && !can_exec_cand) {
        out["verification_note"] = json!("Policy requires external resources; offline execution verification was skipped for unverified items.");
    }
    Ok(out)
}
