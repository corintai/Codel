//! Static checks over caller-specific environments. Only proofs common to all
//! incoming edges survive a join. Short-circuit operands refine the next read.
use super::{check::*, *};
use Expression as E;
use Operator as Op;
// Only predicates over immutable facts can re-establish
// presence after a conditional write. Never reuse a predicate over vars.
type Guarded = Vec<(std::sync::Arc<E>, BTreeSet<String>)>;

#[derive(Clone)]
struct Previous {
    step: String,
    known: BTreeSet<String>,
    guarded: Guarded,
}

#[derive(Clone, Default)]
struct Proof {
    known: BTreeSet<String>,
    // No entry means no writer. A writer without a contract leaves its
    // fields dynamic until a guard selects a known response.
    mappings: BTreeMap<String, Option<codel_lang::FieldTypes>>,
    // Response shapes outlive child-local call IDs. Their marker follows
    // the same guards and overwrite invalidation as the shared root.
    shapes: BTreeMap<String, (String, std::sync::Arc<BTreeMap<String, String>>)>,
    // A successful call is still the writer if all intervening optional
    // replacements were skipped. Step IDs here are local to one Pipeline.
    writers: BTreeMap<String, (String, BTreeSet<String>)>,
    // A conditional replacement preserves the previous fields on SKIPPED,
    // including response markers from children whose step IDs are private.
    before: BTreeMap<String, std::sync::Arc<Previous>>,
    excluded: Vec<std::sync::Arc<E>>,
    guarded: Guarded,
}
impl std::ops::Deref for Proof {
    type Target = BTreeSet<String>;
    fn deref(&self) -> &Self::Target {
        &self.known
    }
}
impl std::ops::DerefMut for Proof {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.known
    }
}
fn immutable(e: &E) -> bool {
    match e {
        E::Literal(_) => true,
        E::FieldAccess(a) => a[0] == "facts",
        E::Call(_, args) => args.iter().all(immutable),
        E::Unary(_, x) => immutable(x),
        E::Binary(l, _, r) => immutable(l) && immutable(r),
    }
}
impl Proof {
    fn holds(&self, expr: &E) -> bool {
        self.proves(expr, true)
    }
    // A false disjunction proves each term false, independent of how the
    // parser balanced the tree. Never infer which branch of a true OR ran.
    fn proves(&self, expr: &E, yes: bool) -> bool {
        // A Boolean table cell can spell an established fact as
        // "facts.enabled == true" instead of just "facts.enabled".
        if let E::Binary(l, op @ (Op::Eq | Op::Ne), r) = expr {
            if let E::Literal(V::Bool(value)) = r.as_ref() {
                let equal = yes == (*op == Op::Eq);
                if self.proves(l, if equal { *value } else { !*value }) {
                    return true;
                }
            }
        }
        match expr {
            E::Literal(v) => v.as_bool() == Some(yes),
            E::Unary(UnaryOperator::Not, inner) => self.proves(inner, !yes),
            E::Binary(l, op, r) if *op == if yes { Op::And } else { Op::Or } => {
                self.proves(l, yes) && self.proves(r, yes)
            }
            E::Binary(l, op, r) if *op == (if yes { Op::Or } else { Op::And })
                && (self.proves(l, yes) || self.proves(r, yes)) => true,
            _ if !yes => self.excluded.iter().any(|e| e.as_ref() == expr),
            _ => self.excluded.iter().any(|e| matches!(e.as_ref(), E::Unary(UnaryOperator::Not, inner) if inner.as_ref() == expr)),
        }
    }
    // A true immutable predicate excludes its inverse (see prove). Split
    // conjunctions only. A branch of an OR is not independently required.
    fn repeated_terms(&self, expr: &E, path: &str, out: &mut BTreeSet<(String, String)>) {
        if let E::Binary(l, Op::And, r) = expr {
            self.repeated_terms(l, path, out);
            self.repeated_terms(r, path, out);
            return;
        }
        // Warn only on a repeated test. An implied disjunction can prove
        // availability without being a duplicate of any earlier guard.
        let repeated = self.excluded.iter().any(|e| match expr {
            E::Unary(UnaryOperator::Not, x) => e.as_ref() == x.as_ref(),
            _ => matches!(e.as_ref(), E::Unary(UnaryOperator::Not, x) if x.as_ref() == expr),
        });
        if repeated {
            out.insert((path.into(), expr.render()));
        }
    }

    fn repeated_guards(
        &self,
        p: &Program,
        w: &V,
        path: &str,
        out: &mut BTreeSet<(String, String)>,
    ) {
        if let Some(all) = w.get("all") {
            for (i, child) in items(all).iter().enumerate() {
                self.repeated_guards(p, child, &format!("{path}/all/{i}"), out);
            }
        } else if let Some(expr) = guard_expr(p, w) {
            self.repeated_terms(&expr, path, out);
        }
    }

    fn present(&mut self, path: &[String]) {
        for i in 2..=path.len() {
            self.insert(path[..i].join("."));
        }
    }
    fn new() -> Self {
        Self::default()
    }
    // Assume only immutable facts here. Do not promote call statuses or
    // mutable values from a hypothetical arm to the enclosing environment.
    fn assume(&mut self, e: &E, yes: bool) {
        match e {
            E::Unary(UnaryOperator::Not, x) => self.assume(x, !yes),
            E::Binary(l, op, r) if *op == if yes { Op::And } else { Op::Or } => {
                self.assume(l, yes);
                self.assume(r, yes);
            }
            _ => self.excluded.push(std::sync::Arc::new(if yes {
                E::Unary(UnaryOperator::Not, Box::new(e.clone()))
            } else {
                e.clone()
            })),
        }
    }

    // To prove a field for A || B, first cover any arm that suffices on
    // its own. In the remaining cases that arm is false, which can expose
    // the next ordered Router, Table or VETO hit. No truth table expansion.
    fn covered(&self, terms: &[&E], guards: &[&E]) -> bool {
        let mut remaining = terms.to_vec();
        let mut case = Proof {
            excluded: self.excluded.clone(),
            ..Proof::default()
        };
        while !remaining.is_empty() {
            let Some(index) = remaining.iter().position(|term| {
                let n = case.excluded.len();
                case.assume(term, true);
                let hit = guards.iter().any(|g| case.holds(g));
                case.excluded.truncate(n);
                hit
            }) else {
                return false;
            };
            case.assume(remaining.swap_remove(index), false);
        }
        true
    }

    fn restore_disjunctions(&mut self) {
        fn flatten<'a>(e: &'a E, out: &mut Vec<&'a E>) {
            if let E::Binary(l, Op::Or, r) = e {
                flatten(l, out);
                flatten(r, out);
            } else {
                out.push(e);
            }
        }
        for excluded in &self.excluded {
            let E::Unary(UnaryOperator::Not, inner) = excluded.as_ref() else {
                continue;
            };
            if !matches!(inner.as_ref(), E::Binary(_, Op::Or, _)) {
                continue;
            }
            let mut terms = vec![];
            flatten(inner, &mut terms);
            let mut by_field = BTreeMap::<_, Vec<&E>>::new();
            for (guard, fields) in &self.guarded {
                for field in fields.iter().filter(|s| !self.known.contains(*s)) {
                    by_field.entry(field).or_default().push(guard);
                }
            }
            for (field, guards) in by_field {
                if self.covered(&terms, &guards) {
                    self.known.insert(field.clone());
                }
            }
        }
    }
    fn restore_guards(&mut self) -> bool {
        let before = self.known.len();
        for (guard, fields) in &self.guarded {
            if self.holds(guard) {
                self.known.extend(fields.iter().cloned());
            }
        }
        if !self.guarded.is_empty() {
            self.restore_disjunctions();
        }
        for (marker, (key, fields)) in &self.shapes {
            if self.known.contains(marker) {
                self.mappings
                    .insert(key.clone(), Some(fields.as_ref().clone()));
            }
        }
        self.known.len() != before
    }
    fn remember(&mut self, guard: &E, fields: BTreeSet<String>) {
        if fields.is_empty() || !immutable(guard) {
            return;
        }
        if let Some((_, xs)) = self.guarded.iter_mut().find(|(e, _)| e.as_ref() == guard) {
            xs.extend(fields);
        } else {
            self.guarded
                .push((std::sync::Arc::new(guard.clone()), fields))
        }
    }
    fn remember_skipped(&mut self, prior: &Proof, key: &str, id: &str, step: &str) {
        let prefix = format!("{key}.");
        let lost = |fields: &BTreeSet<String>| -> BTreeSet<String> {
            fields
                .difference(&self.known)
                .filter(|s| *s == key || s.starts_with(&prefix))
                .cloned()
                .collect()
        };
        let known = lost(&prior.known);
        let guarded: Guarded = prior
            .guarded
            .iter()
            .filter_map(|(guard, fields)| {
                let mut missing = lost(fields);
                if let Some((_, kept)) = self.guarded.iter().find(|(g, _)| g == guard) {
                    missing.retain(|s| !kept.contains(s));
                }
                (!missing.is_empty()).then(|| (guard.clone(), missing))
            })
            .collect();
        if !known.is_empty() || !guarded.is_empty() {
            let marker = format!("{key}.#before.{id}.{step}");
            self.before.insert(
                marker.clone(),
                std::sync::Arc::new(Previous {
                    step: step.to_owned(),
                    known,
                    guarded,
                }),
            );
            self.insert(marker);
        }
    }
    // Hide caller-local writer IDs while preserving guarded markers. They
    // remain under their original root so child assignments invalidate them.
    fn rename_writers(&mut self, from: &str, to: &str) {
        for set in std::iter::once(&mut self.known).chain(self.guarded.iter_mut().map(|(_, xs)| xs))
        {
            let renamed: Vec<_> = set.iter().filter(|s| s.contains(from)).cloned().collect();
            for old in renamed {
                set.remove(&old);
                set.insert(old.replacen(from, to, 1));
            }
        }
    }
    fn retain(&mut self, keep: impl Fn(&String) -> bool) {
        self.known.retain(&keep);
        self.before.retain(|marker, _| keep(marker));
        self.shapes.retain(|marker, _| keep(marker));
        self.mappings.retain(|k, _| keep(k));
        self.writers
            .retain(|_, (key, _)| keep(&format!("{key}.#writer")));
        for (_, xs) in &mut self.guarded {
            xs.retain(&keep);
        }
        self.guarded.retain(|(_, xs)| !xs.is_empty());
    }
}
// Use the same proof representation for YAML groups and inline conditions.
// Balance large groups so their width cannot turn into recursive depth.
fn guard_expr<'a>(p: &'a Program, w: &V) -> Option<std::borrow::Cow<'a, E>> {
    use std::borrow::Cow;
    fn group(p: &Program, xs: &[V], op: Op) -> Option<E> {
        match xs {
            [] => None,
            [x] => Some(guard_expr(p, x)?.into_owned()),
            _ => {
                let (l, r) = xs.split_at(xs.len() / 2);
                Some(E::Binary(
                    Box::new(group(p, l, op)?),
                    op,
                    Box::new(group(p, r, op)?),
                ))
            }
        }
    }
    if let Some(s) = w.as_str() {
        return Some(Cow::Borrowed(&p.expressions[s]));
    }
    let (key, xs) = pairs(w).next()?;
    let xs = items(xs);
    Some(Cow::Owned(match key.as_str() {
        "not" => E::Unary(
            UnaryOperator::Not,
            Box::new(guard_expr(p, xs.first()?)?.into_owned()),
        ),
        "all" => group(p, xs, Op::And)?,
        "any" => group(p, xs, Op::Or)?,
        _ => return None,
    }))
}
fn require(t: &str, want: &str) -> Result<()> {
    if t == want || t == "?" || want == "?" || t == "INTEGER" && want == "NUMBER" {
        Ok(())
    } else {
        Err(ty(&format!("expected {want}, found {t}")))
    }
}
// A null literal is permitted inside a numeric operation. Its result
// still has a numeric type, so it cannot be used as a Boolean or string.
fn numeric_type(t: &str) -> Result<&str> {
    if t == "null" {
        return Ok("NUMBER");
    }
    require(t, "NUMBER")?;
    Ok(t)
}
fn scalar(t: &str) -> Result<()> {
    if matches!(t, "OBJECT" | "null") || t.starts_with("ARRAY") {
        return Err(ty("scalar required"));
    }
    Ok(())
}
fn array_item(t: &str) -> Result<&str> {
    match t {
        "?" => Ok("?"),
        _ => t
            .strip_prefix("ARRAY:")
            .ok_or_else(|| ty("expected scalar array")),
    }
}
fn compatible(a: &str, b: &str) -> Result<()> {
    if a == "NUMBER" && b == "INTEGER" {
        Ok(())
    } else {
        require(a, b)
    }
}
// If one edge alone carries an implication, its inner predicate is
// sufficient only together with a condition excluding the other edge.
// Keep the condition shared across all fields from that implication.
fn branch_guards(side: &Proof, other: &Proof) -> Vec<(E, BTreeSet<String>)> {
    let mut result = vec![];
    if side.guarded.is_empty() {
        return result;
    }
    let Some(outer) = edge_miss(other, side) else {
        return result;
    };
    for (inner, fields) in &side.guarded {
        if other.proves(inner, false) {
            continue;
        }
        let shared = other.guarded.iter().find(|(g, _)| g == inner);
        let needed: BTreeSet<_> = fields
            .iter()
            .filter(|field| {
                !other.contains(*field)
                    && !shared.is_some_and(|(_, set)| set.contains(*field))
                    && !side.contains(*field)
            })
            .cloned()
            .collect();
        if !needed.is_empty() {
            result.push((
                E::Binary(
                    Box::new(outer.clone()),
                    Op::And,
                    Box::new(inner.as_ref().clone()),
                ),
                needed,
            ));
        }
    }
    result
}
fn intersect(a: &mut Proof, b: &Proof) {
    // A path that rules out completion cannot invalidate an implication
    // conditional on that completion. Otherwise require both paths.
    a.writers.retain(|step, (_, skips)| {
        if b.contains(&format!("ran.{step}.#not_completed")) {
            return true;
        }
        if let Some((_, other)) = b.writers.get(step) {
            skips.extend(other.iter().cloned());
            return true;
        }
        false
    });
    for (step, writer) in &b.writers {
        if a.contains(&format!("ran.{step}.#not_completed")) {
            a.writers.insert(step.clone(), writer.clone());
        }
    }
    a.before.extend(b.before.clone());
    a.shapes.extend(b.shapes.clone());
    // An absent writer contributes no shape. Presence is checked separately.
    for (key, fields) in &b.mappings {
        a.mappings
            .entry(key.clone())
            .and_modify(|common| {
                let (Some(common), Some(fields)) = (common.as_mut(), fields.as_ref()) else {
                    *common = None;
                    return;
                };
                common.retain(|field, ty| {
                    let Some(other) = fields.get(field) else {
                        return false;
                    };
                    if ty != other {
                        // Defer incompatible shapes until the field is consumed:
                        // a completion guard can still select one exact response.
                        *ty = match (ty.as_str(), other.as_str()) {
                            ("INTEGER", "NUMBER") | ("NUMBER", "INTEGER") => "NUMBER",
                            _ => "#conflict",
                        }
                        .into();
                    }
                    true
                })
            })
            .or_insert_with(|| fields.clone());
    }
    // A predicate excluded on one edge selects the opposite edge at this join.
    let mut nested = branch_guards(a, b);
    nested.extend(branch_guards(b, a));
    let only_b: BTreeSet<_> = b.known.difference(&a.known).cloned().collect();
    let only_a: BTreeSet<_> = a.known.difference(&b.known).cloned().collect();
    for (guard, fields) in &mut a.guarded {
        // An edge on which the guard is false cannot disprove an
        // implication carried by any earlier Table, VETO or Router exit.
        if b.proves(guard, false) {
            continue;
        }
        let other = b.guarded.iter().find(|(g, _)| g == guard);
        fields.retain(|x| b.contains(x) || other.is_some_and(|(_, xs)| xs.contains(x)));
    }
    for (guard, fields) in &b.guarded {
        let common = if a.proves(guard, false) {
            fields.clone()
        } else {
            fields.intersection(&a.known).cloned().collect()
        };
        a.remember(guard, common)
    }
    // A shared exclusion cannot select either arm of the join.
    for guard in a.excluded.clone() {
        if !b.excluded.contains(&guard) {
            a.remember(&guard, only_b.clone());
        }
    }
    for guard in &b.excluded {
        if !a.excluded.contains(guard) {
            a.remember(guard, only_a.clone());
        }
    }
    for (guard, fields) in nested {
        a.remember(&guard, fields);
    }
    a.guarded.retain(|(_, fields)| !fields.is_empty());
    a.excluded.retain(|g| b.excluded.contains(g));
    a.known.retain(|x| b.contains(x));
    a.restore_guards();
}
/// Refine an already compiled program with logical types from a deployment.
/// Reuse the same reachability, guard and writer analysis as source compilation.
#[derive(Default)]
pub struct ContractTypes {
    pub features: BTreeMap<String, String>,
    pub states: BTreeMap<String, String>,
    pub actions: BTreeMap<String, BTreeMap<String, String>>,
    pub lists: BTreeMap<String, String>,
    pub params: BTreeMap<(String, String), BTreeMap<String, String>>,
    pub responses: BTreeMap<(String, String), BTreeMap<String, String>>,
}
impl ContractTypes {
    pub fn check(&self, p: &Program) -> Result<()> {
        self.checked_feature_types(p).map(drop)
    }

    /// Include the inferred types of formulas that depend on bound sources.
    pub fn checked_feature_types(&self, p: &Program) -> Result<BTreeMap<String, String>> {
        self.checked_types(p).map(|(features, _)| features)
    }

    pub fn checked_types(
        &self,
        p: &Program,
    ) -> Result<(codel_lang::FieldTypes, codel_lang::FieldTypes)> {
        if self.states.is_empty()
            && self.actions.is_empty()
            && self.features.is_empty()
            && self.lists.is_empty()
            && self.params.is_empty()
            && self.responses.is_empty()
        {
            return Ok((p.feature_types.clone(), p.types.variables.clone()));
        }
        verify(p, Some(self))
            .map(|verified| (verified.feature_types, verified.variables))
            .map_err(|mut e| {
                e.code = "E_BINDING".into();
                e
            })
    }
}

#[derive(Default)]
struct Check<'a> {
    contracts: Option<&'a ContractTypes>,
    p: Option<&'a Program>,
    feature_types: BTreeMap<String, String>,
    vars: BTreeMap<String, String>,
    calls: BTreeMap<String, (String, String)>,
    responses: BTreeMap<String, codel_lang::FieldTypes>,
    scope: &'static str,
    scored: bool,
    visited: Proof,
    anonymous: bool,
    nulls: nullability::Analysis,
    scopes: StepScopes,
    repeated: BTreeMap<(String, String), BTreeSet<(String, String)>>,
}
impl Check<'_> {
    fn state_type<'a>(&'a self, id: &str, v: &'a V) -> &'a str {
        self.contracts
            .and_then(|c| c.states.get(id))
            .map(String::as_str)
            .or_else(|| v["value_type"].as_str())
            .unwrap_or("?")
    }
    // The result read has already passed reachability and completion checks.
    // Recover root presence only. A later overwrite can invalidate field proofs.
    fn prove_writes(&self, b: &mut Proof, step: &str, signal: Option<&str>) {
        let Some((kind, target)) = self.calls.get(step) else {
            return;
        };
        let p = self.p.unwrap();
        match (kind.as_str(), signal) {
            ("rule", None) => {
                let rule = &p.resources["rule"][target];
                b.extend(pairs(&rule["set"]).map(|(key, _)| key.clone()));
            }
            ("table", Some(signal)) => {
                let mut rows = p.table_rows[target]
                    .iter()
                    .filter(|r| r["signal"].as_str().unwrap_or("PASS") == signal);
                if let Some(first) = rows.next() {
                    let mut keys: BTreeSet<_> =
                        pairs(&first["set"]).map(|(k, _)| k.clone()).collect();
                    for row in rows {
                        keys.retain(|k| row["set"].get(k).is_some());
                    }
                    b.extend(keys);
                }
            }
            _ => {}
        }
    }
    fn prove_status(&self, b: &mut Proof, step: &str, status: &V, equal: bool) {
        if (status == "COMPLETED" && equal) || (status == "SKIPPED" && !equal) {
            let prefix = format!("completed.{step}.#guard.");
            let guards: Vec<_> = b
                .iter()
                .filter_map(|s| s.strip_prefix(&prefix).map(str::to_owned))
                .collect();
            b.extend(guards);
        }
        let Some((kind, _)) = self.calls.get(step) else {
            return;
        };
        if kind == "pipeline" && status == "SKIPPED" && equal {
            b.insert(format!("ran.{step}.#skipped"));
            self.restore_writers(b);
            return;
        }
        if !matches!(kind.as_str(), "service" | "model" | "graph" | "parallel") {
            if (status == "COMPLETED" && equal) || (status == "SKIPPED" && !equal) {
                b.insert(format!("completed.{step}"));
            }
            return;
        }
        if (status == "COMPLETED" && !equal)
            || (equal && (status == "FAILED" || status == "SKIPPED"))
        {
            b.insert(format!("ran.{step}.#not_completed"));
        }
        if status == "SKIPPED" && equal {
            b.insert(format!("ran.{step}.#skipped"));
            // The completion test may occur on either side of the skip test.
            self.restore_writers(b);
            return;
        }
        if status == "FAILED" && !equal {
            b.insert(format!("ran.{step}.#not_failed"));
        }
        // Skipped calls leave older values intact. A failure writes null.
        let ran = (status == "SKIPPED" && !equal)
            || (equal && (status == "FAILED" || status == "COMPLETED"))
            || b.contains(&format!("ran.{step}"));
        if !ran {
            return;
        }
        b.insert(format!("ran.{step}"));
        let completed =
            (status == "COMPLETED" && equal) || b.contains(&format!("ran.{step}.#not_failed"));
        if completed {
            b.insert(format!("ran.{step}.#completed"));
        }
        self.restore_writers(b);
    }
    fn restore_writers(&self, b: &mut Proof) {
        // A skipped replacement can itself expose another skipped writer.
        // Test in either order and never cross an intervening actual write.
        if !b.before.is_empty() {
            loop {
                let n = b.known.len();
                let mut restored = vec![];
                for (marker, prior) in &b.before {
                    if b.known.contains(marker)
                        && b.known.contains(&format!("ran.{}.#skipped", prior.step))
                    {
                        b.known.extend(prior.known.iter().cloned());
                        restored.extend(prior.guarded.iter().cloned());
                    }
                }
                for (guard, fields) in restored {
                    b.remember(&guard, fields);
                }
                b.restore_guards();
                if n == b.known.len() {
                    break;
                }
            }
        }
        // A condition can establish the writer before or after its status.
        // Running selects a shape even on a possible failure (null), while
        // only completion permits ordinary reads without a null check.
        // A guard can establish execution after the group was already
        // proved not to have failed. Propagate to members in either order.
        for (step, (kind, target)) in &self.calls {
            if kind == "parallel" && b.contains(&format!("ran.{step}")) {
                let completed = b.contains(&format!("ran.{step}.#completed"))
                    || b.contains(&format!("ran.{step}.#not_failed"));
                let pipe = &self.p.unwrap().resources["pipeline"][target];
                if let Some(group) = items(&pipe["step"])
                    .iter()
                    .find(|s| s["id"] == step.as_str())
                {
                    for member in items(&group["parallel"]) {
                        let id = text(&member["id"]);
                        b.insert(format!("ran.{id}"));
                        if completed {
                            b.insert(format!("ran.{id}.#completed"));
                        }
                    }
                }
            }
        }
        for (step, (kind, key)) in &self.calls {
            if !matches!(kind.as_str(), "service" | "model" | "graph")
                || !b.contains(&format!("ran.{step}"))
            {
                continue;
            }
            let completed = b.contains(&format!("ran.{step}.#completed"))
                || b.contains(&format!("ran.{step}.#not_failed"));
            let current = b.contains(&format!("{key}.#writer.{step}"));
            let preserved = completed
                && b.writers.get(step).is_some_and(|(_, skips)| {
                    skips
                        .iter()
                        .all(|s| b.contains(&format!("ran.{s}.#skipped")))
                });
            if !current && !preserved {
                continue;
            }
            b.insert(key.clone());
            if completed {
                b.insert(format!("{key}.#nonnull"));
            }
            if let Some(fields) = self.responses.get(step) {
                b.mappings.insert(key.clone(), Some(fields.clone()));
                b.extend(fields.keys().map(|field| format!("{key}.{field}")));
            }
        }
    }
    fn refine(&self, b: &mut Proof, w: &V, yes: bool) {
        if let Some(guard) = guard_expr(self.p.unwrap(), w) {
            self.prove(b, &guard, yes);
        }
    }
    fn prove(&self, b: &mut Proof, e: &E, yes: bool) {
        nullability::prove_divisor(e, yes, b);
        if immutable(e) && !matches!(e, E::Literal(_)) {
            let inverse = match e {
                E::Unary(UnaryOperator::Not, inner) => inner.as_ref().clone(),
                _ => E::Unary(UnaryOperator::Not, Box::new(e.clone())),
            };
            let excluded = if yes { &inverse } else { e };
            if !b.excluded.iter().any(|x| x.as_ref() == excluded) {
                b.excluded.push(std::sync::Arc::new(excluded.clone()));
            }
        }
        // New guarded writes can appear after the condition became known.
        // A repeated condition or a constant may add no new exclusion.
        if b.restore_guards() {
            self.restore_writers(b);
        }
        match e {
            E::Unary(UnaryOperator::Not, x) => self.prove(b, x, !yes),
            E::Binary(l, op, r) if *op == if yes { Op::And } else { Op::Or } => {
                self.prove(b, l, yes);
                self.prove(b, r, yes)
            }
            E::Call(n, x) if yes && n == "exists" => {
                if let E::FieldAccess(a) = &x[0] {
                    b.present(a);
                }
            }
            E::FieldAccess(a) if yes => {
                if a[0] == "graph" && a.last().is_some_and(|field| field == "complete") {
                    b.insert(format!("{}.#covered", a.join(".")));
                }
                b.insert(a.join("."));
                if let [kind, step, field] = a.as_slice() {
                    if kind == "results" && field == "matched" {
                        self.prove_writes(b, step, None);
                    }
                }
            }
            E::Binary(l, Op::Lt | Op::Le | Op::Gt | Op::Ge, r) if yes => {
                // A failed ordering test can mean either operand was null.
                for operand in [l, r] {
                    if let E::FieldAccess(a) = operand.as_ref() {
                        if a.len() == 2 && a[0] == "feature" {
                            self.nulls.prove(b, &a[1]);
                        }
                    }
                }
            }
            E::Binary(l, op, r) if matches!(op, Op::Eq | Op::Ne) => {
                if let Some(path) = e.variable_null_path() {
                    if yes == (*op == Op::Ne) {
                        b.present(path);
                        b.insert(format!("{}.#nonnull", path.join(".")));
                    }
                    return;
                }
                for (x, y) in [(l, r), (r, l)] {
                    if let E::FieldAccess(a) = &**x {
                        let eq = yes == (*op == Op::Eq);
                        if let E::Literal(v) = &**y {
                            if v.is_null() != eq && a.len() == 2 && a[0] == "feature" {
                                self.nulls.prove(b, &a[1]);
                            }
                            if a.len() == 3 && a[0] == "results" && a[2] == "status" {
                                self.prove_status(b, &a[1], v, eq);
                            }
                            if eq && a.len() == 3 && a[0] == "results" && a[2] == "signal" {
                                if let Some(signal) = v.as_str() {
                                    self.prove_writes(b, &a[1], Some(signal));
                                }
                            }
                            if let Some(t) = v.as_bool() {
                                self.prove(b, x, t == eq)
                            }
                        }
                    }
                }
            }
            _ => (),
        }
    }

    fn fact(&self, path: &str, b: &Proof, test: bool) -> Result<String> {
        let mut field = &self.p.unwrap().input;
        let mut part = String::from("facts");
        if !path.starts_with("facts.") {
            return Err(invalid(path));
        }
        let mut parts = path.split('.').skip(1).peekable();
        while let Some(k) = parts.next() {
            if k.starts_with('[') && field["type"] == "ARRAY" && parts.peek().is_none() {
                if !test && !self.anonymous && !b.contains(path) {
                    return Err(invalid(&format!("unguarded {}", path.replace(".[", "["))));
                }
                return Ok(text(&field["items"]).into());
            }
            field = &field["fields"][k];
            part.push('.');
            part.push_str(k);
            if field.is_null()
                || (!test && !self.anonymous && field["required"] == false && !b.contains(&part))
            {
                return Err(invalid(&format!("unknown or unguarded {part}")));
            }
        }
        if field["type"] == "ARRAY" {
            return Ok(format!("ARRAY:{}", text(&field["items"])));
        }
        Ok(text(&field["type"]).into())
    }
    fn path(&self, a: &[String], b: &Proof, test: bool) -> Result<String> {
        let path = a.join(".");
        let issue = || invalid(&format!("invalid or unguarded {path}"));
        let p = self.p.unwrap();
        let kind = a[0].as_str();
        if kind == "facts" {
            return self.fact(&path, b, test);
        }
        if self.scope == "registry" {
            return Err(issue());
        }
        if path == "total_score" && self.scope == "conclusion" && self.scored {
            return Ok("INTEGER".into());
        }
        if a.len() < 2
            || self.scope == "conclusion" && kind != "vars"
            || test && !matches!(kind, "vars" | "service" | "model" | "graph")
        {
            return Err(issue());
        }
        let id = &a[1];
        let root = a[..2].join(".");
        if self.scope == "params"
            && !matches!(kind, "vars" | "feature" | "service" | "model" | "graph")
        {
            return Err(issue());
        }
        if matches!(kind, "service" | "model" | "graph" | "vars") {
            if kind != "vars" && self.scope == "entry" {
                return Err(issue());
            }
            // Pipeline-local outputs have no type until a caller is selected.
            if self.anonymous && kind != "vars" {
                return Ok("?".into());
            }
            let t = self.vars.get(&root).ok_or_else(issue)?;
            if (!test || kind != "vars")
                && !self.anonymous
                && !b.contains(&root)
                && !b.contains(&path)
            {
                return Err(issue());
            }
            if !test
                && !self.anonymous
                && t == "OBJECT"
                && !b.contains(&format!("{root}.#nonnull"))
                && !b.contains(&format!("{path}.#nonnull"))
            {
                return Err(invalid(&format!(
                    "nullable {path}: guard with != null or a COMPLETED status"
                )));
            }
            if a.len() == 2 {
                return Ok(t.clone());
            }
            if t != "OBJECT" && t != "?" {
                return Err(issue());
            }
            if kind == "graph" {
                return match a[2].as_str() {
                    "complete" if a.len() == 3 => Ok("BOOLEAN".into()),
                    "count" if a.len() == 3 && b.contains(&format!("{root}.complete.#covered")) => {
                        Ok("INTEGER".into())
                    }
                    _ => Err(issue()),
                };
            }
            if kind == "model" && a.len() != 3 {
                return Err(issue());
            }
            if let Some(Some(map)) = b.mappings.get(&root) {
                if let Some(ty) = map.get(&a[2]) {
                    if ty == "#conflict" {
                        return Err(err(
                            "E_BINDING",
                            format!("incompatible response types for {path}"),
                        ));
                    }
                    if ty != "?" && a.len() > 3 {
                        return Err(issue());
                    }
                    return Ok(ty.clone());
                }
                if !b.contains(&a[..3].join(".")) {
                    return Err(issue());
                }
            }
            return Ok("?".into());
        }
        if kind == "results" {
            if self.scope != "step" || a.len() != 3 || !b.contains(&root) {
                return Err(issue());
            }
            if a[2] == "status" {
                return Ok("STRING".into());
            }
            if !b.contains(&format!("completed.{id}")) {
                return Err(issue());
            }
            return match (
                self.calls.get(id).map(|(kind, _)| kind.as_str()),
                a[2].as_str(),
            ) {
                (Some("rule"), "matched") => Ok("BOOLEAN".into()),
                (Some("pipeline" | "ruleset" | "table"), "signal") => Ok("STRING".into()),
                _ => Err(issue()),
            };
        }
        if kind == "feature" && a.len() == 2 {
            self.feature_facts(id, b, &mut Proof::new())?;
            return Ok(self.feature_types[id].clone());
        }
        if a.len() != 3 || kind != "state" {
            return Err(issue());
        }
        let v = p.get(kind, id)?;
        self.fact(text(&v["key"]), b, false)?;
        match a[2].as_str() {
            "found" => Ok("BOOLEAN".into()),
            "value" if self.anonymous || b.contains(&format!("{root}.found")) => {
                Ok(self.state_type(id, v).into())
            }
            _ => Err(issue()),
        }
    }
    fn feature_facts(&self, id: &str, b: &Proof, seen: &mut Proof) -> Result<()> {
        if !seen.insert(id.into()) {
            return Ok(());
        }
        let p = self.p.unwrap();
        let v = p.get("feature", id)?;
        for d in &p.dependencies[id] {
            self.feature_facts(d, b, seen)?
        }
        let q = &v["lookup"]["equals"];
        for val in std::iter::once(&v["dimension_value"]).chain(pairs(q).map(|x| x.1)) {
            if let Some(s) = val.as_str() {
                for part in &p.templates[s] {
                    if let Part::Expr(x) = part {
                        let E::FieldAccess(parts) = &p.expressions[x] else {
                            return Err(invalid(x));
                        };
                        let t = self.fact(&parts.join("."), b, false)?;
                        scalar(&t)?;
                    }
                }
            }
        }
        if let Some(s) = v["expression"].as_str() {
            let mut todo = vec![&p.expressions[s]];
            while let Some(x) = todo.pop() {
                match x {
                    E::FieldAccess(a) if a.len() > 1 && a[0] == "facts" => {
                        require(&self.fact(&a.join("."), b, false)?, "NUMBER")?
                    }
                    E::Binary(l, _, r) => {
                        todo.push(l);
                        todo.push(r)
                    }
                    E::Unary(_, x) => todo.push(x),
                    E::Call(_, args) => todo.extend(args),
                    _ => (),
                }
            }
        }
        for w in filters(v) {
            if let E::Binary(_, op, r) = &p.expressions[text(w)] {
                let t = self.expression(r, b)?;
                if matches!(op, Op::Regex | Op::StartsWith | Op::EndsWith) {
                    require(&t, "STRING")?;
                }
                if matches!(op, Op::Contains | Op::NotContains) {
                    scalar(&t)?;
                }
                if matches!(op, Op::Gt | Op::Ge | Op::Lt | Op::Le) {
                    require(&t, "NUMBER")?;
                }
                if matches!(op, Op::Eq | Op::Ne) && t != "null" {
                    scalar(&t)?;
                }
                if matches!(op, Op::In | Op::NotIn) != t.starts_with("ARRAY") {
                    return Err(ty("invalid row predicate operand"));
                }
            }
        }
        Ok(())
    }
    fn expression(&self, e: &E, b: &Proof) -> Result<String> {
        let p = self.p.unwrap();
        Ok(match e {
            E::Literal(V::Array(v)) => {
                let t = v.first().map(scalar_type).unwrap_or("?");
                for x in v {
                    compatible(t, scalar_type(x))?
                }
                format!("ARRAY:{t}")
            }
            E::Literal(x) => scalar_type(x).into(),
            // Formula references were resolved by collect(). Both bare and
            // qualified names refer to already inferred dependencies.
            E::FieldAccess(a) if self.scope == "formula" && (a.len() == 1 || a[0] == "feature") => {
                self.feature_types[a.last().unwrap()].clone()
            }
            E::FieldAccess(a) => self.path(a, b, false)?,
            E::Call(name, args) => {
                let function = Builtin::resolve(name, args.len())?;
                if function == Builtin::Exists {
                    let E::FieldAccess(a) = &args[0] else {
                        return Err(invalid("expected path"));
                    };
                    if matches!(a[0].as_str(), "service" | "model" | "graph") {
                        return Err(invalid("use a call output null guard"));
                    }
                    self.path(a, b, true)?;
                    return Ok("BOOLEAN".into());
                }
                let first = self.expression(&args[0], b)?;
                let second = || self.expression(&args[1], b);
                use Builtin::*;
                match function {
                    Exists => unreachable!(),
                    Min | Max => {
                        let first = numeric_type(&first)?;
                        let other = second()?;
                        match (first, numeric_type(&other)?) {
                            ("INTEGER", "INTEGER") => "INTEGER",
                            ("NUMBER", _) | (_, "NUMBER") => "NUMBER",
                            _ => "?",
                        }
                        .into()
                    }
                    Abs | Sqrt | Ceil | Floor | Round | Trunc => {
                        let first = numeric_type(&first)?;
                        match function {
                            Abs => first.into(),
                            Sqrt => "NUMBER".into(),
                            _ => "INTEGER".into(),
                        }
                    }
                    Length | Lower | Upper | Trim => {
                        require(&first, "STRING")?;
                        if function == Length {
                            "INTEGER"
                        } else {
                            "STRING"
                        }
                        .into()
                    }
                    Size => {
                        array_item(&first)?;
                        "INTEGER".into()
                    }
                    Intersects | Subset => {
                        compatible(array_item(&first)?, array_item(&second()?)?)?;
                        "BOOLEAN".into()
                    }
                }
            }
            E::Unary(op, x) => {
                let t = self.expression(x, b)?;
                if *op == UnaryOperator::Negate {
                    numeric_type(&t)?.into()
                } else {
                    require(&t, "BOOLEAN")?;
                    t
                }
            }
            E::Binary(l, op, r) => {
                if let Some(path) = e.variable_null_path() {
                    let ty = self.path(path, b, true)?;
                    if ty != "OBJECT" || path.len() != 2 {
                        scalar(&ty)?;
                    }
                    return Ok("BOOLEAN".into());
                }
                let left = self.expression(l, b)?;
                let mut right_env = b.clone();
                if matches!(op, Op::And | Op::Or) {
                    self.prove(&mut right_env, l, *op == Op::And)
                }
                if matches!(op, Op::In | Op::NotIn) {
                    scalar(&left)?;
                    if let E::FieldAccess(a) = &**r {
                        if a[0] == "list" {
                            if matches!(self.scope, "registry" | "params" | "conclusion") {
                                return Err(invalid("List unavailable here"));
                            }
                            let list = p.get("list", &a[1..].join("."))?;
                            if let Some(t) =
                                self.contracts.and_then(|c| c.lists.get(&a[1..].join(".")))
                            {
                                require(&left, t).map_err(|_| {
                                    err(
                                        "E_BINDING",
                                        format!(
                                            "List {} expects {t}, found {left}",
                                            text(&list["from"])
                                        ),
                                    )
                                })?;
                            }
                            return Ok("BOOLEAN".into());
                        }
                        if a[0] != "facts" {
                            return Err(invalid("expected fact array"));
                        }
                    }
                    let right = self.expression(r, b)?;
                    compatible(
                        &left,
                        right
                            .strip_prefix("ARRAY:")
                            .ok_or_else(|| ty("expected array"))?,
                    )?;
                } else {
                    let right = self.expression(r, &right_env)?;
                    match op {
                        Op::And | Op::Or => {
                            require(&left, "BOOLEAN")?;
                            require(&right, "BOOLEAN")?
                        }
                        Op::Contains | Op::NotContains => {
                            scalar(&right)?;
                            if let Some(item) = left.strip_prefix("ARRAY:") {
                                compatible(item, &right)?;
                            } else if left != "?" {
                                require(&left, "STRING")?;
                                require(&right, "STRING")?;
                            }
                        }
                        Op::StartsWith | Op::EndsWith | Op::Regex => {
                            require(&left, "STRING")?;
                            require(&right, "STRING")?
                        }
                        Op::Eq | Op::Ne => {
                            if left != "null" {
                                scalar(&left)?;
                            }
                            if right != "null" {
                                scalar(&right)?;
                            }
                            if left != "null" && right != "null" {
                                compatible(&left, &right)?
                            }
                        }
                        Op::Lt | Op::Le | Op::Gt | Op::Ge => {
                            numeric_type(&left)?;
                            numeric_type(&right)?;
                        }
                        Op::Add | Op::Sub | Op::Mul | Op::Mod | Op::Div => {
                            let left = numeric_type(&left)?;
                            let right = numeric_type(&right)?;
                            return Ok(
                                if left == "INTEGER" && right == "INTEGER" && *op != Op::Div {
                                    "INTEGER"
                                } else if *op != Op::Div && (left == "?" || right == "?") {
                                    "?"
                                } else {
                                    "NUMBER"
                                }
                                .into(),
                            );
                        }
                        Op::In | Op::NotIn => unreachable!("membership checked above"),
                    }
                }
                // Patterns and substrings are not whole status or signal values.
                if !matches!(op, Op::Eq | Op::Ne | Op::In | Op::NotIn) {
                    return Ok("BOOLEAN".into());
                }
                for (x, y) in [(l, r), (r, l)] {
                    if let (E::FieldAccess(a), E::Literal(lit)) = (&**x, &**y) {
                        if a[0] == "results" && a.len() == 3 && !lit.is_null() {
                            for s in lit
                                .as_array()
                                .map(Vec::as_slice)
                                .unwrap_or(std::slice::from_ref(lit))
                            {
                                let (k, target) = &self.calls[&a[1]];

                                let ok = match a[2].as_str() {
                                    "status" => {
                                        s == "COMPLETED"
                                            || s == "SKIPPED"
                                            || (s == "FAILED"
                                                && matches!(
                                                    k.as_str(),
                                                    "service" | "model" | "graph" | "parallel"
                                                ))
                                    }
                                    "signal" if k == "pipeline" => {
                                        items(&p.get(k, target)?["decision"])
                                            .iter()
                                            .any(|x| x["results"]["outcome"] == *s)
                                    }
                                    "signal" if k == "table" => p.table_rows[target]
                                        .iter()
                                        .any(|x| x.get("signal").map_or(s == "PASS", |v| v == s)),
                                    "signal" if p.get(k, target)?["mode"] == "VETO" => {
                                        s == "PASS" || s == "DECLINE"
                                    }
                                    "signal" => items(&p.get(k, target)?["conclusion"])
                                        .iter()
                                        .any(|x| x["signal"] == *s),
                                    _ => true,
                                };
                                if !ok {
                                    return Err(invalid("impossible status or signal"));
                                }
                            }
                        }
                    }
                }
                "BOOLEAN".into()
            }
        })
    }
    fn check_nulls(&mut self, e: &E, b: &Proof, site: (&str, &str, &str), accepts_null: bool) {
        if self.contracts.is_some() || self.nulls.nullable.is_empty() {
            return;
        }
        match e {
            E::FieldAccess(a) if !accepts_null && a.len() == 2 && a[0] == "feature" => {
                self.nulls.read(self.p.unwrap(), site, b, &a[1])
            }
            E::Unary(op, x) => {
                self.check_nulls(x, b, site, accepts_null && *op == UnaryOperator::Negate)
            }
            E::Call(name, args) => {
                let propagate =
                    accepts_null && Builtin::resolve(name, args.len()).is_ok_and(|f| f.numeric());
                for x in args {
                    self.check_nulls(x, b, site, propagate);
                }
            }
            E::Binary(l, op @ (Op::And | Op::Or), r) => {
                self.check_nulls(l, b, site, false);
                let mut right = b.clone();
                self.prove(&mut right, l, *op == Op::And);
                self.check_nulls(r, &right, site, false);
            }
            E::Binary(l, op, r) => {
                // Follow null propagation through arithmetic, but never through
                // a function that requires a concrete value, such as length().
                let safe = match op {
                    Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge => true,
                    Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Mod => accepts_null,
                    _ => false,
                };
                self.check_nulls(l, b, site, safe);
                self.check_nulls(r, b, site, safe);
            }
            _ => (),
        }
    }
    fn checked_value(
        &mut self,
        x: &V,
        b: &Proof,
        kind: &str,
        id: &str,
        path: &str,
    ) -> Result<String> {
        let p = self.p.unwrap();
        let ty = self
            .value(x, b)
            .map_err(|e| p.locate_source(e, kind, id, path))?;
        if let Some(parts) = x.as_str().and_then(|key| p.templates.get(key)) {
            for part in parts {
                if let Part::Expr(key) = part {
                    self.check_nulls(&p.expressions[key], b, (kind, id, path), false);
                }
            }
        }
        Ok(ty)
    }
    fn cond(&mut self, w: &V, b: &Proof, kind: &str, id: &str, path: &str) -> Result<()> {
        // Inspect the incoming proof before the guard refines it. A shared
        // resource can only lose candidates on subsequent visits.
        if self.contracts.is_none()
            && path == "/when"
            && !w.is_null()
            && matches!(kind, "pipeline" | "rule")
        {
            let mut terms = BTreeSet::new();
            b.repeated_guards(self.p.unwrap(), w, path, &mut terms);
            self.repeated
                .entry((kind.into(), id.into()))
                .and_modify(|common| common.retain(|term| terms.contains(term)))
                .or_insert(terms);
        }
        if let Some(s) = w.as_str() {
            let p = self.p.unwrap();
            let expr = &p.expressions[s];
            let locate = |e| p.locate_source(e, kind, id, path);
            require(&self.expression(expr, b).map_err(locate)?, "BOOLEAN").map_err(locate)?;
            self.check_nulls(expr, b, (kind, id, path), false);
        }
        for (k, xs) in pairs(w) {
            let mut env = b.clone();
            for (index, x) in items(xs).iter().enumerate() {
                self.cond(x, &env, kind, id, &format!("{path}/{k}/{index}"))?;
                self.refine(&mut env, x, k == "all")
            }
        }
        Ok(())
    }
    fn value(&self, x: &V, b: &Proof) -> Result<String> {
        let p = self.p.unwrap();
        if let Some(s) = x.as_str() {
            let parts = &p.templates[s];
            for part in parts {
                if let Part::Expr(key) = part {
                    let t = self.expression(&p.expressions[key], b)?;
                    if t == "null" {
                        return Err(ty("bare null"));
                    }
                    if parts.len() == 1 {
                        return Ok(t);
                    }
                    scalar(&t)?
                }
            }
        }
        Ok(scalar_type(x).into())
    }

    // Collect request-wide writer types before following any route. Presence
    // remains caller-specific. Revisit a dependent expression only when one
    // of its inputs acquires a type or widens from INTEGER to NUMBER.
    fn declarations(&mut self) -> Result<()> {
        let p = self.p.unwrap();
        self.anonymous = true;
        self.scope = "rule";
        let writes: Vec<_> =
            p.all("rule")
                .map(|(id, r)| (id, None, r))
                .chain(p.table_rows.iter().flat_map(|(id, rows)| {
                    rows.iter().enumerate().map(move |(i, r)| (id, Some(i), r))
                }))
                .flat_map(|(id, row, r)| pairs(&r["set"]).map(move |(k, v)| (id, row, k, v)))
                .collect();
        let mut readers: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (index, &(_, _, key, val)) in writes.iter().enumerate() {
            self.vars.entry(key.clone()).or_insert_with(|| "?".into());
            if let Some(s) = val.as_str() {
                if let [Part::Expr(expr)] = p.templates[s].as_slice() {
                    let mut todo = vec![&p.expressions[expr]];
                    while let Some(e) = todo.pop() {
                        match e {
                            E::FieldAccess(a) if a.len() >= 2 && a[0] == "vars" => {
                                readers.entry(a[..2].join(".")).or_default().push(index)
                            }
                            E::Binary(l, _, r) => {
                                todo.push(l);
                                todo.push(r);
                            }
                            E::Unary(_, x) => todo.push(x),
                            E::Call(_, args) => todo.extend(args),
                            _ => {}
                        }
                    }
                }
            }
        }
        for (_, pipe) in p.all("pipeline") {
            for step in items(&pipe["step"]) {
                let key = text(&step["output"]);
                if key.starts_with("vars.") {
                    self.writer(key, "OBJECT".into())?;
                }
            }
        }
        let empty = Proof::new();
        let mut pending: BTreeSet<_> = (0..writes.len()).collect();
        while let Some(i) = pending.pop_first() {
            let (id, row, key, val) = writes[i];
            let locate = |e: Error| {
                let (kind, path) = match row {
                    Some(i) => {
                        let table = &p.resources["table"][id];
                        let path = if i == items(&table["rows"]).len() {
                            format!("/default/{key}")
                        } else {
                            let j = items(&table["inputs"]).len()
                                + items(&table["outputs"])
                                    .iter()
                                    .position(|name| name == key)
                                    .expect("declared table output");
                            format!("/rows/{i}/{j}")
                        };
                        ("table", path)
                    }
                    None => return p.locate_source(e, "rule", id, &format!("/set/{key}")),
                };
                p.locate_source(e, kind, id, &path)
            };
            let t = self.value(val, &empty).map_err(locate)?;
            scalar(&t).map_err(locate)?;
            let old = self.vars[key].clone();
            self.writer(key, t).map_err(locate)?;
            if self.vars[key] != old {
                if let Some(deps) = readers.get(key) {
                    pending.extend(deps);
                }
            }
        }
        self.anonymous = false;
        Ok(())
    }

    fn writer(&mut self, key: &str, t: String) -> Result<()> {
        if let Some(old) = self.vars.get(key) {
            compatible(&t, old)?;
            if t == "?" || old == "NUMBER" && t == "INTEGER" {
                return Ok(());
            }
        }
        self.vars.insert(key.into(), t);
        Ok(())
    }
    fn rule(&mut self, id: &str, b: &mut Proof) -> Result<()> {
        let p = self.p.unwrap();
        self.visited.insert(id.into());
        self.scope = "rule";
        let v = p.get("rule", id)?;
        self.cond(&v["when"], b, "rule", id, "/when")?;
        let mut matched = b.clone();
        self.refine(&mut matched, &v["when"], true);
        let mut writes = vec![];
        for (key, val) in pairs(&v["set"]) {
            let locate = |e| p.locate_source(e, "rule", id, &format!("/set/{key}"));
            let t = self.checked_value(val, &matched, "rule", id, &format!("/set/{key}"))?;
            scalar(&t).map_err(locate)?;
            writes.push((key, t))
        }
        for (key, t) in writes {
            self.writer(key, t)
                .map_err(|e| p.locate_source(e, "rule", id, &format!("/set/{key}")))?;
            b.mappings.remove(key);
            b.retain(|x| !x.starts_with(&format!("{key}.")));
            if v["when"] == "true" {
                b.insert(key.clone());
            } else if let Some(guard) = guard_expr(p, &v["when"]) {
                b.remember(&guard, BTreeSet::from([key.clone()]));
                b.restore_guards();
            }
        }
        Ok(())
    }
    fn table(&mut self, id: &str, b: &mut Proof) -> Result<()> {
        self.visited.insert(id.into());
        self.scope = "rule";
        let p = self.p.unwrap();
        let mut exits = Vec::new();
        let table = &p.resources["table"][id];
        for (i, row) in p.table_rows[id].iter().enumerate() {
            let cells = items(&table["rows"][i]);
            let mut tests = items(&row["when"]["all"]).iter();
            let mut proof = b.clone();
            for (j, cell) in cells.iter().take(items(&table["inputs"]).len()).enumerate() {
                if cell == "*" {
                    continue;
                }
                let test = tests.next().unwrap_or(&row["when"]);
                self.cond(test, &proof, "table", id, &format!("/rows/{i}/{j}"))?;
                self.refine(&mut proof, test, true);
            }
            let mut hit = b.clone();
            self.refine(&mut hit, &row["when"], true);
            let mut writes = Vec::new();
            for (key, val) in pairs(&row["set"]) {
                let path = if i == items(&table["rows"]).len() {
                    format!("/default/{key}")
                } else {
                    let col = items(&table["inputs"]).len()
                        + items(&table["outputs"])
                            .iter()
                            .position(|k| k == key)
                            .expect("table output");
                    format!("/rows/{i}/{col}")
                };
                let t = self.checked_value(val, &hit, "table", id, &path)?;
                scalar(&t)?;
                writes.push((key, t));
            }
            for (key, t) in writes {
                self.writer(key, t)?;
                hit.mappings.remove(key);
                hit.retain(|x| !x.starts_with(&format!("{key}.")));
                hit.insert(key.clone());
            }
            exits.push(hit);
            self.refine(b, &row["when"], false);
        }
        *b = exits.pop().ok_or_else(|| bad("empty table"))?;
        join_ordered_exits(b, exits);
        Ok(())
    }
    fn ruleset(&mut self, id: &str, b: &mut Proof) -> Result<()> {
        let p = self.p.unwrap();
        self.visited.insert(id.into());
        let v = p.get("ruleset", id)?;
        let mut scored = false;
        let mut exits = Vec::new();
        let mut reachable = true;
        for rule in items(&v["rules"]) {
            let r = p.get("rule", text(rule))?;
            scored |= r.get("score").is_some();
            if v["mode"] != "VETO" {
                self.rule(text(rule), b).map_err(|e| e.via(id))?;
                continue;
            }
            // A veto hit exits immediately. Only misses reach the next rule.
            let mut hit = b.clone();
            self.rule(text(rule), &mut hit).map_err(|e| e.via(id))?;
            let when = &r["when"];
            if reachable && when != "false" {
                self.refine(&mut hit, when, true);
                hit.extend(pairs(&r["set"]).map(|(k, _)| k.clone()));
                exits.push(hit);
            }
            reachable &= when != "true";
            self.refine(b, when, false);
        }
        if !reachable {
            *b = exits.pop().ok_or_else(|| bad("missing veto exit"))?;
        }
        join_ordered_exits(b, exits);
        self.scope = "conclusion";
        self.scored = scored;
        let mut env = b.clone();
        for (i, row) in items(&v["conclusion"]).iter().enumerate() {
            self.cond(
                &row["when"],
                &env,
                "ruleset",
                id,
                &format!("/conclusion/{i}/when"),
            )?;
            self.refine(&mut env, &row["when"], false)
        }
        Ok(())
    }
    // Each incoming proof already intersects the local control-flow edges.
    // A shared Pipeline may be checked again under a different caller.
    fn record_scope(&mut self, id: &str, step: &str, proof: &Proof) {
        if self.contracts.is_some() {
            return;
        }
        let mut visible = BTreeSet::new();
        for entry in &proof.known {
            let path = entry.strip_suffix(".#nonnull").unwrap_or(entry);
            if path.contains('#') {
                continue;
            }
            let Some((kind, key)) = path.split_once('.') else {
                continue;
            };
            match kind {
                "facts" => {
                    visible.insert(path.to_owned());
                }
                "feature" | "service" | "model" if entry.ends_with(".#nonnull") => {
                    visible.insert(path.to_owned());
                }
                "graph" if entry.ends_with(".#nonnull") => {
                    if key.contains('.') {
                        visible.insert(path.to_owned());
                    } else {
                        visible.insert(format!("{path}.complete"));
                        if proof.contains(&format!("{path}.complete.#covered")) {
                            visible.insert(format!("{path}.count"));
                        }
                    }
                }
                "vars"
                    if entry.ends_with(".#nonnull")
                        || self.vars.get(path).is_some_and(|t| t != "OBJECT") =>
                {
                    visible.insert(path.to_owned());
                }
                "state" if key.ends_with(".found") => {
                    visible.insert(path.to_owned());
                    if let Some(base) = path.strip_suffix(".found") {
                        visible.insert(format!("{base}.value"));
                    }
                }
                "results" if !key.contains('.') => {
                    visible.insert(format!("{path}.status"));
                    if proof.contains(&format!("completed.{key}")) {
                        match self.calls.get(key).map(|(kind, _)| kind.as_str()) {
                            Some("rule") => {
                                visible.insert(format!("{path}.matched"));
                            }
                            Some("pipeline" | "table" | "ruleset") => {
                                visible.insert(format!("{path}.signal"));
                            }
                            _ => (),
                        }
                    }
                }
                _ => (),
            }
        }
        self.scopes
            .entry(id.into())
            .or_default()
            .entry(step.into())
            .and_modify(|prior| prior.retain(|path| visible.contains(path)))
            .or_insert(visible);
    }

    fn pipeline(&mut self, id: &str, b: &mut Proof) -> Result<()> {
        let p = self.p.unwrap();
        self.visited.insert(id.into());
        let v = p.get("pipeline", id)?;
        self.scope = "entry";
        self.cond(&v["when"], b, "pipeline", id, "/when")?;
        self.refine(b, &v["when"], true);
        let plan = &p.steps[id];
        let rows = items(&v["step"]);
        let mut incoming = BTreeMap::from([(plan.entry(rows), b.clone())]);

        for &i in &plan.order {
            let s = &rows[i];
            let step_id = text(&s["id"]);
            let mut current = incoming
                .remove(step_id)
                .ok_or_else(|| graph("unreachable step"))?;
            self.restore_writers(&mut current);
            self.record_scope(id, step_id, &current);
            self.scope = "step";
            let guard = &s["when"];
            self.cond(guard, &current, "pipeline", id, &format!("/step/{i}/when"))?;
            let mut env = current.clone();
            self.refine(&mut env, guard, true);
            let k = step_kind(s)?;
            let target = text(&s[k]);
            let mut predicate = guard_expr(p, guard);
            // A child runs only if both the caller and its entry allow it.
            if k == "pipeline" {
                if let Some(entry) = guard_expr(p, &p.get(k, target)?["when"]) {
                    predicate = Some(match predicate {
                        None => entry,
                        Some(call) => std::borrow::Cow::Owned(E::Binary(
                            Box::new(call.into_owned()),
                            Op::And,
                            Box::new(entry.into_owned()),
                        )),
                    });
                }
            }
            let conditional = predicate.as_deref().is_some_and(|g| !current.holds(g));
            match k {
                "router" => {
                    let (fallback, routes) = items(&s["route"])
                        .split_last()
                        .ok_or_else(|| bad("missing default route"))?;
                    for (j, route) in routes.iter().enumerate() {
                        self.cond(
                            &route["when"],
                            &env,
                            "pipeline",
                            id,
                            &format!("/step/{i}/route/{j}/when"),
                        )?;
                        let mut branch = env.clone();
                        self.refine(&mut branch, &route["when"], true);
                        merge(&mut incoming, text(&route["next"]), branch);
                        self.refine(&mut env, &route["when"], false)
                    }
                    if conditional {
                        intersect(&mut env, &current)
                    }
                    merge(&mut incoming, text(&fallback["next"]), env);
                    continue;
                }
                "parallel" | "service" | "model" | "graph" => {
                    self.scope = "params";
                    let before = env.clone();
                    let calls = if k == "parallel" {
                        items(&s[k])
                    } else {
                        std::slice::from_ref(s)
                    };
                    for (member, s) in calls.iter().enumerate() {
                        let path = if k == "parallel" {
                            format!("/step/{i}/parallel/{member}")
                        } else {
                            format!("/step/{i}")
                        };
                        let kind = step_kind(s)?;
                        if kind == "graph"
                            && !matches!(
                                self.fact(text(&s["start"]), &before, false)?.as_str(),
                                "STRING" | "INTEGER"
                            )
                        {
                            return Err(ty("Graph start requires a string or integer"));
                        }
                        let (service, operation) = if kind == "service" {
                            service_target(s)?
                        } else {
                            (text(&s[kind]), "")
                        };
                        let signature = (service.to_owned(), operation.to_owned());
                        let expected = self.contracts.and_then(|c| c.params.get(&signature));
                        for (param, val) in pairs(&s["params"]) {
                            let field = format!("{path}/params/{param}");
                            let locate = |e| p.locate_source(e, "pipeline", id, &field);
                            let actual =
                                self.checked_value(val, &before, "pipeline", id, &field)?;
                            if kind == "model" {
                                scalar(&actual).map_err(locate)?;
                            }
                            if let Some(t) = expected.and_then(|m| m.get(param)) {
                                let ty = if actual.starts_with("ARRAY:") {
                                    "ARRAY"
                                } else {
                                    &actual
                                };
                                require(ty, t).map_err(|_| {
                                    locate(err(
                                        "E_BINDING",
                                        format!(
                                            "{}.{param} expects {t}, found {ty}",
                                            text(&s[kind])
                                        ),
                                    ))
                                })?;
                            }
                        }
                        let key = s["output"]
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| format!("{kind}.{}", text(&s["id"])));
                        let response = self.contracts.and_then(|c| c.responses.get(&signature));
                        self.writer(&key, "OBJECT".into())?;
                        env.retain(|x| !x.starts_with(&format!("{key}.")));
                        if let Some(fields) = response {
                            env.extend(fields.keys().map(|field| format!("{key}.{field}")));
                            if key.starts_with("vars.") {
                                let marker = format!("{key}.#shape.{id}.{}", text(&s["id"]));
                                env.shapes.insert(
                                    marker.clone(),
                                    (key.clone(), std::sync::Arc::new(fields.clone())),
                                );
                                env.insert(marker);
                            }
                            self.responses.insert(text(&s["id"]).into(), fields.clone());
                            env.mappings.insert(key.clone(), Some(fields.clone()));
                        } else {
                            env.mappings.insert(key.clone(), None);
                        }
                        let member = text(&s["id"]);
                        self.calls.insert(member.into(), (kind.into(), key.clone()));
                        current.insert(format!("results.{member}"));
                        env.insert(format!("results.{member}"));
                        env.insert(format!("ran.{member}"));
                        env.insert(key);
                    }
                    if k == "parallel" {
                        self.calls
                            .insert(step_id.into(), ("parallel".into(), id.into()));
                        env.insert(format!("ran.{step_id}"));
                        current.insert(format!("results.{step_id}"));
                        env.insert(format!("results.{step_id}"));
                    }
                }
                "state" => {
                    let v = p.get(k, target)?;
                    self.fact(text(&v["key"]), &env, false)?;
                    let path = format!("/step/{i}/value");
                    let locate = |e| p.locate_source(e, "pipeline", id, &path);
                    let actual = self.checked_value(&s["value"], &env, "pipeline", id, &path)?;
                    let t = self.state_type(target, v);
                    if s["operation"] == "INCREMENT" && !matches!(t, "INTEGER" | "?") {
                        return Err(locate(ty("INCREMENT requires INTEGER State")));
                    }
                    scalar(&actual).map_err(locate)?;
                    require(
                        &actual,
                        if s["operation"] == "INCREMENT" {
                            "INTEGER"
                        } else {
                            t
                        },
                    )
                    .map_err(locate)?;
                    env.insert(format!("state.{target}.found"));
                }
                _ => {
                    match k {
                        "rule" => self.rule(target, &mut env).map_err(|e| e.via(id))?,
                        "table" => self
                            .table(target, &mut env)
                            .map_err(|e| p.locate_source(e, k, target, "").via(id))?,
                        "ruleset" => self
                            .ruleset(target, &mut env)
                            .map_err(|e| p.locate_source(e, k, target, "").via(id))?,
                        "pipeline" => {
                            let old = std::mem::take(&mut self.calls);
                            let responses = std::mem::take(&mut self.responses);
                            let local = |s: &str| {
                                s.starts_with("results.")
                                    || s.starts_with("completed.")
                                    || s.starts_with("ran.")
                                    || s.starts_with("service.")
                                    || s.starts_with("model.")
                                    || s.starts_with("graph.")
                            };
                            let old_vars = self.vars.clone();
                            self.vars.retain(|x, _| !local(x));
                            let mut child = env.clone();
                            // Do not expose parent step names to the child. An
                            // inert per-root marker survives exactly when no
                            // child path replaces that root, including nesting.
                            child.writers.clear();
                            child.before.clear();
                            child.retain(|s| !local(s));
                            let hidden = format!(".#caller.{id}.");
                            child.rename_writers(".#writer.", &hidden);
                            let marker = format!(".#unchanged.{id}");
                            for (key, _) in env.writers.values() {
                                if key.starts_with("vars.") {
                                    child.insert(format!("{key}{marker}"));
                                }
                            }
                            self.pipeline(target, &mut child)
                                .map_err(|e| p.locate_source(e, k, target, "").via(id))?;
                            let mut writers = std::mem::take(&mut env.writers);
                            writers.retain(|_, (key, _)| {
                                local(key) || child.contains(&format!("{key}{marker}"))
                            });
                            let before = std::mem::take(&mut env.before);
                            env.retain(|s| local(s));
                            env.before = before;
                            env.writers = writers;
                            child.retain(|s| {
                                !local(s) && !s.contains(".#writer.") && !s.ends_with(&marker)
                            });
                            child.rename_writers(&hidden, ".#writer.");
                            // Exclusions are over immutable facts, including
                            // the entry condition missing from the caller.
                            env.excluded = child.excluded;
                            env.extend(child.known);
                            env.shapes.extend(child.shapes);
                            env.mappings.extend(child.mappings);
                            for (guard, fields) in child.guarded {
                                env.remember(&guard, fields)
                            }
                            self.vars.retain(|x, _| !local(x));
                            self.vars
                                .extend(old_vars.into_iter().filter(|(s, _)| local(s)));
                            self.calls = old;
                            self.responses = responses;
                        }
                        _ => return Err(graph("invalid call")),
                    }
                    self.calls.insert(step_id.into(), (k.into(), target.into()));
                    current.insert(format!("results.{step_id}"));
                    env.insert(format!("results.{step_id}"));
                    env.insert(format!("completed.{step_id}"));
                }
            }
            if conditional {
                let added: BTreeSet<String> =
                    env.known.difference(&current.known).cloned().collect();
                if k == "service" {
                    let key = &self.calls[step_id].1;
                    for (prior, (target, skips)) in &current.writers {
                        if target == key && !env.contains(&format!("ran.{prior}.#not_completed")) {
                            let mut required = skips.clone();
                            required.insert(step_id.to_owned());
                            env.writers.insert(prior.clone(), (key.clone(), required));
                        }
                    }
                }
                // When the step is skipped, the other edge excludes its
                // immutable guard. This also scopes nested Rule writes.
                if let Some(g) = predicate.as_deref().filter(|g| immutable(g)) {
                    self.prove(&mut current, g, false);
                }
                intersect(&mut env, &current);
                if k == "service" {
                    env.remember_skipped(&current, &self.calls[step_id].1, id, step_id);
                } else if k == "pipeline" {
                    for key in current
                        .mappings
                        .keys()
                        .filter(|key| key.starts_with("vars."))
                    {
                        env.remember_skipped(&current, key, id, step_id);
                    }
                }
                // A completed call proves its own guard, including Feature checks.
                for key in added.iter().filter(|key| {
                    (key.starts_with("feature.") && key.ends_with(".#nonnull"))
                        || key.ends_with(".#nonzero")
                }) {
                    env.insert(format!("completed.{step_id}.#guard.{key}"));
                }
                if let Some(predicate) = predicate {
                    env.remember(&predicate, added);
                    env.restore_guards();
                }
            }
            // A skipped call preserves the prior output. Only a positive
            // completion test may recover this conditional writer.
            if matches!(k, "service" | "model" | "graph" | "parallel") {
                for call in std::iter::once(s)
                    .chain(items(&s["parallel"]))
                    .filter(|call| call.get("parallel").is_none())
                {
                    let member = text(&call["id"]);
                    let key = &self.calls[member].1;
                    env.insert(format!("{key}.#writer.{member}"));
                    env.writers
                        .insert(member.to_owned(), (key.clone(), BTreeSet::new()));
                }
            }
            merge(&mut incoming, text(&s["next"]), env);
        }
        *b = incoming.remove("end").ok_or_else(|| graph("missing end"))?;
        self.restore_writers(b);
        self.scope = "step";
        let mut env = b.clone();
        for (i, row) in items(&v["decision"]).iter().enumerate() {
            self.cond(
                &row["when"],
                &env,
                "pipeline",
                id,
                &format!("/decision/{i}/when"),
            )?;
            let mut selected = env.clone();
            self.refine(&mut selected, &row["when"], true);
            for (key, x) in pairs(&row["results"]["set"]) {
                let path = format!("/decision/{i}/results/set/{key}");
                scalar(&self.checked_value(x, &selected, "pipeline", id, &path)?)
                    .map_err(|e| p.locate_source(e, "pipeline", id, &path))?;
            }
            for (j, intent) in items(&row["results"]["actions"]).iter().enumerate() {
                let decl = p.get("action", text(&intent["action"]))?;
                for (key, x) in pairs(&intent["params"]) {
                    let path = format!("/decision/{i}/results/actions/{j}/params/{key}");
                    let locate = |e| p.locate_source(e, "pipeline", id, &path);
                    let actual = self.checked_value(x, &selected, "pipeline", id, &path)?;
                    scalar(&actual).map_err(locate)?;
                    let expected = self
                        .contracts
                        .and_then(|c| c.actions.get(text(&intent["to"])))
                        .and_then(|m| m.get(key))
                        .map(String::as_str)
                        .or_else(|| decl["params"][key].as_str())
                        .unwrap_or("?");
                    require(&actual, expected).map_err(locate)?;
                }
            }
            self.refine(&mut env, &row["when"], false)
        }
        Ok(())
    }
}
// Fold first-match exits from the end. Every later hit and the default
// already carry the miss of this row. Joining in evaluation order instead
// builds a growing expression for all earlier bypasses at every row.
fn join_ordered_exits(tail: &mut Proof, exits: Vec<Proof>) {
    for hit in exits.into_iter().rev() {
        intersect(tail, &hit);
    }
}

fn edge_miss(edge: &Proof, other: &Proof) -> Option<E> {
    fn disjunction(terms: &[&E]) -> E {
        if let [term] = terms {
            return (*term).clone();
        }
        let (l, r) = terms.split_at(terms.len() / 2);
        E::Binary(Box::new(disjunction(l)), Op::Or, Box::new(disjunction(r)))
    }
    let terms: Vec<_> = edge
        .excluded
        .iter()
        .filter(|e| !other.excluded.contains(e))
        .map(|e| e.as_ref())
        .collect();
    (!terms.is_empty()).then(|| disjunction(&terms))
}

fn merge<'a>(paths: &mut BTreeMap<&'a str, Proof>, key: &'a str, b: Proof) {
    paths
        .entry(key)
        .and_modify(|x| merge_proofs(x, &b))
        .or_insert(b);
}
fn merge_proofs(x: &mut Proof, b: &Proof) {
    // Two incoming edges may bypass the same writer for different
    // reasons. The union is unreachable if BOTH edges are excluded.
    // Factor shared conditions before combining the remaining ones.
    let left = edge_miss(x, b);
    let right = edge_miss(b, x);
    intersect(x, b);
    if let (Some(l), Some(r)) = (left, right) {
        x.excluded.push(std::sync::Arc::new(E::Binary(
            Box::new(l),
            Op::And,
            Box::new(r),
        )));
    }
}
// Cache the longest suffix, not just whether a node has been visited.
fn dependency_depth<'a>(
    p: &'a Program,
    id: &'a str,
    active: &mut BTreeSet<&'a str>,
    depths: &mut BTreeMap<&'a str, usize>,
) -> Result<usize> {
    if let Some(&depth) = depths.get(id) {
        return Ok(depth);
    }
    if !active.insert(id) {
        return Err(graph("cyclic Feature dependencies"));
    }
    if active.len() > 128 {
        return Err(graph("Feature dependency depth exceeds 128"));
    }
    let mut depth = 1;
    for x in &p.dependencies[id] {
        depth = depth.max(1 + dependency_depth(p, x, active, depths)?);
    }
    if depth > 128 {
        return Err(graph("Feature dependency depth exceeds 128"));
    }
    active.remove(id);
    depths.insert(id, depth);
    Ok(depth)
}
pub(super) struct Verified {
    pub variables: codel_lang::FieldTypes,
    pub feature_types: BTreeMap<String, String>,
    pub nullable_features: BTreeSet<String>,
    pub scopes: StepScopes,
    pub warnings: Vec<V>,
}

pub(super) fn verify(p: &Program, contracts: Option<&ContractTypes>) -> Result<Verified> {
    let mut c = Check {
        contracts,
        p: Some(p),
        scope: "registry",
        ..Default::default()
    };
    let mut depths = BTreeMap::new();
    let mut seen = Proof::new();
    c.anonymous = true;
    for id in p.dependencies.keys() {
        let locate = |e| p.locate_source(e, "feature", id, "");
        dependency_depth(p, id, &mut BTreeSet::new(), &mut depths).map_err(locate)?;
        c.feature_facts(id, &Proof::new(), &mut seen)
            .map_err(locate)?
    }
    // Infer once per Feature, with dependencies before their readers. Explicit
    // ordering dependencies need not be numeric unless used in the formula.
    let mut ordered: Vec<_> = depths.into_iter().collect();
    ordered.sort_by_key(|(_, depth)| *depth);
    c.scope = "formula";
    for (id, _) in ordered {
        let v = p.get("feature", id)?;
        let ty = if let Some(s) = v["expression"].as_str() {
            let numeric = c
                .expression(&p.expressions[s], &Proof::new())
                .and_then(|ty| {
                    require(&ty, "NUMBER")?;
                    Ok(ty)
                });
            numeric.map_err(|e| p.locate_source(e, "feature", id, "/expression"))?
        } else {
            contracts
                .and_then(|c| c.features.get(id))
                .cloned()
                .unwrap_or_else(|| aggregate_type(text(&v["method"]), "?").into())
        };
        if contracts.is_none() {
            c.nulls.infer(p, id, v);
        }
        c.feature_types.insert(id.into(), ty);
    }
    c.anonymous = false;
    for (_, v) in p.all("state") {
        let t = c.fact(text(&v["key"]), &Proof::new(), true)?;
        if !matches!(t.as_str(), "STRING" | "INTEGER") {
            return Err(ty("invalid external fact type"));
        }
    }
    // Anonymous declarations cannot see a caller's Service/Model signature.
    // Carry only global writer types across callers. Iterate until those types
    // stop widening (? -> concrete, INTEGER -> NUMBER), then all prior reads
    // have also been checked against the final declarations.
    let declared = loop {
        c.declarations()?;
        let declared = c.vars.clone();
        let mut prior = Proof::new();
        for (i, row) in items(&p.registry).iter().enumerate() {
            c.scope = "registry";
            c.cond(&row["when"], &prior, "registry", "", &format!("/{i}/when"))?;
            let mut b = prior.clone();
            c.refine(&mut b, &row["when"], true);
            c.refine(&mut prior, &row["when"], false);
            let id = text(&row["pipeline"]);
            c.calls.clear();
            c.responses.clear();
            c.vars.retain(|key, _| key.starts_with("vars."));
            c.pipeline(id, &mut b)
                .map_err(|e| p.locate_source(e, "pipeline", id, ""))?
        }
        for k in ["pipeline", "ruleset", "rule", "table"] {
            for (id, _) in p.all(k) {
                if !c.visited.contains(id) {
                    let mut b = Proof::new();
                    c.calls.clear();
                    c.responses.clear();
                    c.vars.retain(|key, _| key.starts_with("vars."));
                    match k {
                        "rule" => c.rule(id, &mut b)?,
                        "table" => c.table(id, &mut b)?,
                        "ruleset" => c.ruleset(id, &mut b)?,
                        _ => c.pipeline(id, &mut b)?,
                    }
                }
            }
        }
        c.vars.retain(|key, _| key.starts_with("vars."));
        if declared == c.vars {
            break declared;
        }
        c.visited = Proof::new();
        c.scopes.clear();
        c.repeated.clear();
    };
    let mut warnings = c.nulls.warnings;
    for ((kind, id), terms) in c.repeated {
        for (path, condition) in terms {
            let location = p.locate_source(err("W_REDUNDANT_GUARD", ""), &kind, &id, &path);
            warnings.push(json!({
                "code": location.code, "source": location.source, "field": location.field,
                "span": location.span, "kind": kind, "id": id, "condition": condition,
                "message": format!("Every path to {kind} {id} already guarantees {condition}. Review this repeated guard.")
            }));
        }
    }
    Ok(Verified {
        variables: declared.into_iter().filter(|(_, t)| t != "?").collect(),
        feature_types: c.feature_types,
        nullable_features: c.nulls.nullable,
        scopes: c.scopes,
        warnings,
    })
}
