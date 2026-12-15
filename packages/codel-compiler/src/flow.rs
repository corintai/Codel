//! Static checks over caller-specific environments. Only proofs common to all
//! incoming edges survive a join. Short-circuit operands refine the next read.
use super::{check::*, *};
use Expression as E;
use Operator as Op;
// Only an identical predicate over immutable facts can re-establish
// presence after a conditional write. Never reuse a predicate over vars.
#[derive(Clone, Default)]
struct Proof {
    known: BTreeSet<String>,
    // Keys guaranteed by every possible mapped writer of a Service output.
    mappings: BTreeMap<String, BTreeSet<String>>,
    excluded: Vec<std::sync::Arc<E>>,
    guarded: Vec<(std::sync::Arc<E>, BTreeSet<String>)>,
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
        E::Call(n, args) => n == "exists" && args.iter().all(immutable),
        E::Unary(_, x) => immutable(x),
        E::Binary(l, _, r) => immutable(l) && immutable(r),
    }
}
impl Proof {
    fn new() -> Self {
        Self::default()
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
    fn retain(&mut self, keep: impl Fn(&String) -> bool) {
        self.known.retain(&keep);
        self.mappings.retain(|k, _| keep(k));
        for (_, xs) in &mut self.guarded {
            xs.retain(&keep);
        }
        self.guarded.retain(|(_, xs)| !xs.is_empty());
    }
}
fn prove(b: &mut Proof, e: &E, yes: bool) {
    if immutable(e) && !matches!(e, E::Literal(_)) {
        let inverse = match e {
            E::Unary(UnaryOperator::Not, inner) => inner.as_ref().clone(),
            _ => E::Unary(UnaryOperator::Not, Box::new(e.clone())),
        };
        let (holds, excluded) = if yes { (e, &inverse) } else { (&inverse, e) };
        if let Some((_, fields)) = b.guarded.iter().find(|(key, _)| key.as_ref() == holds) {
            b.known.extend(fields.iter().cloned());
        }
        if !b.excluded.iter().any(|x| x.as_ref() == excluded) {
            b.excluded.push(std::sync::Arc::new(excluded.clone()));
        }
    }
    match e {
        E::Unary(UnaryOperator::Not, x) => prove(b, x, !yes),
        E::Binary(l, op, r) if *op == if yes { Op::And } else { Op::Or } => {
            prove(b, l, yes);
            prove(b, r, yes)
        }
        E::Call(n, x) if yes && n == "exists" => {
            if let E::FieldAccess(a) = &x[0] {
                for i in 2..=a.len() {
                    b.insert(a[..i].join("."));
                }
            }
        }
        E::FieldAccess(a) if yes => {
            b.insert(a.join("."));
        }
        E::Binary(l, op, r) if matches!(op, Op::Eq | Op::Ne) => {
            for (x, y) in [(l, r), (r, l)] {
                if let E::FieldAccess(a) = &**x {
                    let eq = yes == (*op == Op::Eq);
                    if let E::Literal(v) = &**y {
                        if a.len() == 3
                            && a[0] == "results"
                            && a[2] == "status"
                            && ((v == "COMPLETED" && eq) || (v == "SKIPPED" && !eq))
                        {
                            b.insert(format!("completed.{}", a[1]));
                        }
                        if let Some(t) = v.as_bool() {
                            prove(b, x, t == eq)
                        }
                    }
                }
            }
        }
        _ => (),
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
fn refine(p: &Program, b: &mut Proof, w: &V, yes: bool) {
    if let Some(guard) = guard_expr(p, w) {
        prove(b, &guard, yes);
    }
}
fn require(t: &str, want: &str) -> Result<()> {
    if t == want || t == "?" || want == "?" || t == "INTEGER" && want == "NUMBER" {
        Ok(())
    } else {
        Err(ty(&format!("expected {want}, found {t}")))
    }
}
fn scalar(t: &str) -> Result<()> {
    if matches!(t, "OBJECT" | "null") || t.starts_with("ARRAY") {
        return Err(ty("scalar required"));
    }
    Ok(())
}
fn compatible(a: &str, b: &str) -> Result<()> {
    if a == "NUMBER" && b == "INTEGER" {
        Ok(())
    } else {
        require(a, b)
    }
}
fn intersect(a: &mut Proof, b: &Proof) {
    // An absent writer contributes no shape. Presence is checked separately.
    for (key, fields) in &b.mappings {
        a.mappings
            .entry(key.clone())
            .and_modify(|common| common.retain(|field| fields.contains(field)))
            .or_insert_with(|| fields.clone());
    }
    // A predicate excluded on one edge selects the opposite edge at this join.
    let only_b: BTreeSet<_> = b.known.difference(&a.known).cloned().collect();
    let only_a: BTreeSet<_> = a.known.difference(&b.known).cloned().collect();
    for (guard, fields) in &mut a.guarded {
        let other = b.guarded.iter().find(|(g, _)| g == guard);
        fields.retain(|x| b.contains(x) || other.is_some_and(|(_, xs)| xs.contains(x)));
    }
    for (guard, fields) in &b.guarded {
        let common = fields.intersection(&a.known).cloned().collect();
        a.remember(guard, common)
    }
    for guard in a.excluded.clone() {
        a.remember(&guard, only_b.clone());
    }
    for guard in &b.excluded {
        a.remember(guard, only_a.clone());
    }
    a.excluded.retain(|g| b.excluded.contains(g));
    a.known.retain(|x| b.contains(x))
}
#[derive(Default)]
struct Check<'a> {
    p: Option<&'a Program>,
    vars: BTreeMap<String, String>,
    calls: BTreeMap<String, (String, String)>,
    scope: &'static str,
    scored: bool,
    visited: Proof,
    anonymous: bool,
}
impl Check<'_> {
    fn fact(&self, path: &str, b: &Proof, test: bool) -> Result<String> {
        let mut field = &self.p.unwrap().input;
        let mut part = String::from("facts");
        if !path.starts_with("facts.") {
            return Err(invalid(path));
        }
        let mut parts = path.split('.').skip(1).peekable();
        while let Some(k) = parts.next() {
            if k.starts_with('[') && field["type"] == "ARRAY" && parts.peek().is_none() {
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
        if a.len() < 2 || self.scope == "conclusion" && kind != "vars" || test && kind != "vars" {
            return Err(issue());
        }
        let id = &a[1];
        let root = a[..2].join(".");
        if self.scope == "params" && !matches!(kind, "vars" | "feature" | "service") {
            return Err(issue());
        }
        if kind == "service" || kind == "vars" {
            if kind == "service" && self.scope == "entry" {
                return Err(issue());
            }
            let t = self.vars.get(&root).ok_or_else(issue)?;
            if !test && !self.anonymous && !b.contains(&root) && !b.contains(&path) {
                return Err(issue());
            }
            if a.len() == 2 {
                return Ok(t.clone());
            }
            if t != "OBJECT" && t != "?" {
                return Err(issue());
            }
            if let Some(map) = b.mappings.get(&root) {
                if !map.contains(&a[2]) && !b.contains(&a[..3].join(".")) {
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
            let v = p.get("feature", id)?;
            self.feature_facts(id, b, &mut Proof::new())?;
            return Ok(match text(&v["method"]) {
                "COUNT" | "DISTINCT" | "TIME_SINCE" => "INTEGER",
                _ => "?",
            }
            .into());
        }
        if a.len() != 3 || !matches!(kind, "model" | "graph" | "content" | "state") {
            return Err(issue());
        }
        let v = p.get(kind, id)?;
        for key in ["source", "start", "key"] {
            if let Some(s) = v[key].as_str() {
                self.fact(s, b, false)?;
            }
        }
        for (_, val) in pairs(&v["params"]) {
            self.fact(text(val), b, false)?;
        }
        match (kind, a[2].as_str()) {
            ("model", s) => Ok(v["fields"][s].as_str().ok_or_else(issue)?.into()),
            ("state", "found") | ("graph" | "content", "complete") => Ok("BOOLEAN".into()),
            ("state", "value") if b.contains(&format!("{root}.found")) => {
                Ok(text(&v["value_type"]).into())
            }
            ("graph", "count") if b.contains(&format!("{root}.complete")) => Ok("INTEGER".into()),
            ("content", "matched") if b.contains(&format!("{root}.complete")) => {
                Ok("BOOLEAN".into())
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
        let q = &v["lookup"]["query_key"];
        for val in [&v["dimension_value"], q]
            .into_iter()
            .chain(pairs(q).map(|x| x.1))
        {
            if let Some(s) = val.as_str() {
                for part in &p.templates[s] {
                    if let Part::Expr(x) = part {
                        scalar(&self.fact(x, b, false)?)?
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
                if matches!(op, Op::Regex | Op::Contains | Op::StartsWith | Op::EndsWith) {
                    require(&t, "STRING")?;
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
            E::FieldAccess(a) => self.path(a, b, false)?,
            E::Call(n, args) => {
                if n != "exists" {
                    return Err(invalid("unknown function"));
                }
                let E::FieldAccess(a) = &args[0] else {
                    return Err(invalid("expected path"));
                };
                self.path(a, b, true)?;
                "BOOLEAN".into()
            }
            E::Unary(op, x) => {
                let t = self.expression(x, b)?;
                require(
                    &t,
                    if *op == UnaryOperator::Not {
                        "BOOLEAN"
                    } else {
                        "NUMBER"
                    },
                )?;
                t
            }
            E::Binary(l, op, r) => {
                let left = self.expression(l, b)?;
                let mut right_env = b.clone();
                if matches!(op, Op::And | Op::Or) {
                    prove(&mut right_env, l, *op == Op::And)
                }
                if matches!(op, Op::In | Op::NotIn) {
                    scalar(&left)?;
                    if let E::FieldAccess(a) = &**r {
                        if a[0] == "list" {
                            if matches!(self.scope, "registry" | "params" | "conclusion") {
                                return Err(invalid("List unavailable here"));
                            }
                            let list = p.get("list", &a[1..].join("."))?;
                            if matches!(text(&list["match_type"]), "PREFIX" | "REGEX") {
                                require(&left, "STRING")?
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
                        Op::Contains | Op::StartsWith | Op::EndsWith | Op::Regex => {
                            require(&left, "STRING")?;
                            require(&right, "STRING")?
                        }
                        Op::Eq | Op::Ne => {
                            if left == "null" {
                                scalar(&right)?
                            } else if right == "null" {
                                scalar(&left)?
                            } else {
                                scalar(&left)?;
                                scalar(&right)?;
                                compatible(&left, &right)?
                            }
                        }
                        _ => {
                            require(&left, "NUMBER")?;
                            require(&right, "NUMBER")?;
                            if matches!(op, Op::Add | Op::Sub | Op::Mul | Op::Mod | Op::Div) {
                                return Ok(if left == "INTEGER"
                                    && right == "INTEGER"
                                    && *op != Op::Div
                                {
                                    "INTEGER"
                                } else if *op != Op::Div && (left == "?" || right == "?") {
                                    "?"
                                } else {
                                    "NUMBER"
                                }
                                .into());
                            }
                        }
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
                                let res = p.get(k, target)?;
                                let ok = match a[2].as_str() {
                                    "status" => s == "COMPLETED" || s == "SKIPPED",
                                    "signal" if k == "pipeline" => items(&res["decision"])
                                        .iter()
                                        .any(|x| x["results"]["outcome"] == *s),
                                    "signal" if k == "table" => items(&res["rows"])
                                        .iter()
                                        .any(|x| x.get("signal").map_or(s == "PASS", |v| v == s)),
                                    "signal" if res["mode"] == "VETO" => {
                                        s == "PASS" || s == "DECLINE"
                                    }
                                    "signal" => {
                                        items(&res["conclusion"]).iter().any(|x| x["signal"] == *s)
                                    }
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
    fn cond(&self, w: &V, b: &Proof) -> Result<()> {
        if let Some(s) = w.as_str() {
            require(
                &self.expression(&self.p.unwrap().expressions[s], b)?,
                "BOOLEAN",
            )?
        }
        for (k, xs) in pairs(w) {
            let mut env = b.clone();
            for x in items(xs) {
                self.cond(x, &env)?;
                refine(self.p.unwrap(), &mut env, x, k == "all")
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

    fn writer(&mut self, key: &str, t: String) -> Result<()> {
        if let Some(old) = self.vars.get(key) {
            compatible(&t, old)?;
            if old == "NUMBER" && t == "INTEGER" {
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
        self.cond(&v["when"], b)?;
        let mut matched = b.clone();
        refine(p, &mut matched, &v["when"], true);
        let mut writes = vec![];
        for (key, val) in pairs(&v["set"]) {
            let t = self.value(val, &matched)?;
            scalar(&t)?;
            writes.push((key, t))
        }
        for (key, t) in writes {
            self.writer(key, t)?;
            b.mappings.remove(key);
            b.retain(|x| !x.starts_with(&format!("{key}.")));
            if v["when"] == "true" {
                b.insert(key.clone());
            } else if let Some(guard) = guard_expr(p, &v["when"]) {
                b.remember(&guard, BTreeSet::from([key.clone()]));
            }
        }
        Ok(())
    }
    fn table(&mut self, id: &str, b: &mut Proof) -> Result<()> {
        self.visited.insert(id.into());
        self.scope = "rule";
        let p = self.p.unwrap();
        let mut exits: Option<Proof> = None;
        for row in &p.table_rows[id] {
            self.cond(&row["when"], b)?;
            let mut hit = b.clone();
            refine(p, &mut hit, &row["when"], true);
            let mut writes = Vec::new();
            for (key, val) in pairs(&row["set"]) {
                let t = self.value(val, &hit)?;
                scalar(&t)?;
                writes.push((key, t));
            }
            for (key, t) in writes {
                self.writer(key, t)?;
                hit.mappings.remove(key);
                hit.retain(|x| !x.starts_with(&format!("{key}.")));
                hit.insert(key.clone());
            }
            match &mut exits {
                Some(prior) => intersect(prior, &hit),
                None => exits = Some(hit),
            }
            refine(p, b, &row["when"], false);
        }
        *b = exits.ok_or_else(|| bad("empty table"))?;
        Ok(())
    }
    fn ruleset(&mut self, id: &str, b: &mut Proof) -> Result<()> {
        let p = self.p.unwrap();
        self.visited.insert(id.into());
        let v = p.get("ruleset", id)?;
        let mut scored = false;
        let mut exits: Option<Proof> = None;
        let mut reachable = true;
        for rule in items(&v["rules"]) {
            let r = p.get("rule", text(rule))?;
            scored |= r.get("score").is_some();
            if v["mode"] != "VETO" {
                self.rule(text(rule), b)?;
                continue;
            }
            // A veto hit exits immediately. Only misses reach the next rule.
            let mut hit = b.clone();
            self.rule(text(rule), &mut hit)?;
            let when = &r["when"];
            if reachable && when != "false" {
                refine(p, &mut hit, when, true);
                hit.extend(pairs(&r["set"]).map(|(k, _)| k.clone()));
                match &mut exits {
                    Some(prior) => intersect(prior, &hit),
                    None => exits = Some(hit),
                }
            }
            reachable &= when != "true";
            refine(p, b, when, false);
        }
        if let Some(hit) = exits {
            if reachable {
                intersect(b, &hit)
            } else {
                *b = hit
            }
        }
        self.scope = "conclusion";
        self.scored = scored;
        let mut env = b.clone();
        for row in items(&v["conclusion"]) {
            self.cond(&row["when"], &env)?;
            refine(p, &mut env, &row["when"], false)
        }
        Ok(())
    }
    fn pipeline(&mut self, id: &str, b: &mut Proof) -> Result<()> {
        let p = self.p.unwrap();
        self.visited.insert(id.into());
        let v = p.get("pipeline", id)?;
        self.scope = "entry";
        self.cond(&v["when"], b)?;
        refine(p, b, &v["when"], true);
        let plan = &p.steps[id];
        let rows = items(&v["steps"]);
        let mut incoming = BTreeMap::from([(plan.entry(rows), b.clone())]);

        for &i in &plan.order {
            let s = &rows[i];
            let step_id = text(&s["id"]);
            let mut current = incoming
                .remove(step_id)
                .ok_or_else(|| graph("unreachable step"))?;
            self.scope = "step";
            let guard = &s["when"];
            self.cond(guard, &current)?;
            let mut env = current.clone();
            refine(p, &mut env, guard, true);
            let k = step_kind(s)?;
            let target = text(&s[k]);
            let mut conditional = guard.as_str() != Some("true") && !guard.is_null();
            match k {
                "router" => {
                    let (fallback, routes) = items(&s["routes"])
                        .split_last()
                        .ok_or_else(|| bad("missing default route"))?;
                    for route in routes {
                        self.cond(&route["when"], &env)?;
                        let mut branch = env.clone();
                        refine(p, &mut branch, &route["when"], true);
                        merge(&mut incoming, text(&route["next"]), branch);
                        refine(p, &mut env, &route["when"], false)
                    }
                    if conditional {
                        intersect(&mut env, &current)
                    }
                    merge(&mut incoming, text(&fallback["next"]), env);
                    continue;
                }
                "parallel" | "service" => {
                    self.scope = "params";
                    let before = env.clone();
                    let calls = if k == "parallel" {
                        items(&s[k])
                    } else {
                        std::slice::from_ref(s)
                    };
                    for s in calls {
                        let (service, operation) = service_target(s)?;
                        let op = &p.get("service", service)?["operations"][operation];
                        let mut params: BTreeMap<_, _> = pairs(&op["params"]).collect();
                        params.extend(pairs(&s["params"]));
                        for val in params.values() {
                            self.value(val, &before)?;
                        }
                        let key = s["output"]
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| format!("service.{}", text(&s["id"])));
                        let m = &op["response"]["mapping"];
                        let mapped = pairs(m).next().is_some();
                        self.writer(&key, if mapped { "OBJECT" } else { "?" }.into())?;
                        env.retain(|x| !x.starts_with(&format!("{key}.")));
                        if mapped {
                            let fields: BTreeSet<_> = pairs(m).map(|(k, _)| k.clone()).collect();
                            // Keep per-field proofs for reads under the same immutable guard.
                            env.extend(fields.iter().map(|field| format!("{key}.{field}")));
                            env.mappings.insert(key.clone(), fields);
                        } else {
                            env.mappings.remove(&key);
                        }
                        env.insert(key);
                    }
                }
                "state" => {
                    let v = p.get(k, target)?;
                    self.fact(text(&v["key"]), &env, false)?;
                    let t = text(&v["value_type"]);
                    if s["operation"] == "INCREMENT" && t != "INTEGER" {
                        return Err(ty("INCREMENT requires INTEGER State"));
                    }
                    require(&self.value(&s["value"], &env)?, t)?;
                    env.insert(format!("state.{target}.found"));
                }
                _ => {
                    match k {
                        "rule" => self.rule(target, &mut env)?,
                        "table" => self.table(target, &mut env)?,
                        "ruleset" => self.ruleset(target, &mut env)?,
                        "pipeline" => {
                            conditional |= p.get(k, target)?.get("when").is_some();
                            let old = std::mem::take(&mut self.calls);
                            let local = |s: &str| {
                                s.starts_with("results.")
                                    || s.starts_with("completed.")
                                    || s.starts_with("service.")
                            };
                            let old_vars = self.vars.clone();
                            self.vars.retain(|x, _| !local(x));
                            let mut child = env.clone();
                            child.retain(|s| !local(s));
                            self.pipeline(target, &mut child)?;
                            env.retain(|s| local(s));
                            child.retain(|s| !local(s));
                            env.extend(child.known);
                            env.mappings.extend(child.mappings);
                            for (guard, fields) in child.guarded {
                                env.remember(&guard, fields)
                            }
                            self.vars.retain(|x, _| !local(x));
                            self.vars
                                .extend(old_vars.into_iter().filter(|(s, _)| local(s)));
                            self.calls = old;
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
                let added = env.known.difference(&current.known).cloned().collect();
                intersect(&mut env, &current);
                // A child can still reject a reached call at its own entry guard.
                if k != "pipeline" || p.get(k, target)?.get("when").is_none() {
                    if let Some(predicate) = guard_expr(p, guard) {
                        env.remember(&predicate, added)
                    }
                }
            }
            merge(&mut incoming, text(&s["next"]), env);
        }
        *b = incoming.remove("end").ok_or_else(|| graph("missing end"))?;
        self.scope = "step";
        let mut env = b.clone();
        for row in items(&v["decision"]) {
            self.cond(&row["when"], &env)?;
            let mut selected = env.clone();
            refine(p, &mut selected, &row["when"], true);
            for (_, x) in pairs(&row["results"]["set"]) {
                scalar(&self.value(x, &selected)?)?
            }
            refine(p, &mut env, &row["when"], false)
        }
        Ok(())
    }
}
fn merge<'a>(paths: &mut BTreeMap<&'a str, Proof>, key: &'a str, b: Proof) {
    paths
        .entry(key)
        .and_modify(|x| intersect(x, &b))
        .or_insert(b);
}
fn deps(p: &Program, id: &str, active: &mut Proof, done: &mut Proof) -> Result<()> {
    if done.contains(id) {
        return Ok(());
    }
    if !active.insert(id.into()) || active.len() > 128 {
        return Err(graph("cyclic or excessive Feature dependencies"));
    }
    for x in &p.dependencies[id] {
        deps(p, x, active, done)?
    }
    active.remove(id);
    done.insert(id.into());
    Ok(())
}
pub fn verify(p: &Program) -> Result<()> {
    let mut c = Check {
        p: Some(p),
        scope: "registry",
        ..Default::default()
    };
    let mut seen = Proof::new();
    for id in p.dependencies.keys() {
        deps(p, id, &mut Proof::new(), &mut seen)?;
        c.anonymous = true;
        c.feature_facts(id, &Proof::new(), &mut Proof::new())?
    }
    c.anonymous = false;
    for (k, key) in [
        ("model", "params"),
        ("graph", "start"),
        ("state", "key"),
        ("content", "source"),
    ] {
        for (_, v) in p.all(k) {
            if k == "model" {
                for (_, x) in pairs(&v[key]) {
                    scalar(&c.fact(text(x), &Proof::new(), true)?)?
                }
            } else {
                let t = c.fact(text(&v[key]), &Proof::new(), true)?;
                if t != "STRING" && (t != "INTEGER" || k == "content") {
                    return Err(ty("invalid external fact type"));
                }
            }
        }
    }
    for r in p
        .all("rule")
        .map(|(_, r)| r)
        .chain(p.table_rows.values().flatten())
    {
        for (k, _) in pairs(&r["set"]) {
            c.vars.insert(k.clone(), "?".into());
        }
    }
    let declared = c.vars.clone();
    let mut prior = Proof::new();
    for row in items(&p.registry) {
        c.scope = "registry";
        c.cond(&row["when"], &prior)?;
        let mut b = prior.clone();
        refine(p, &mut b, &row["when"], true);
        refine(p, &mut prior, &row["when"], false);
        let id = text(&row["pipeline"]);
        c.calls.clear();
        c.vars.clone_from(&declared);
        c.pipeline(id, &mut b)
            .map_err(|e| e.at(&p.origins[&("pipeline".into(), id.into())], "/pipeline"))?
    }
    for k in ["pipeline", "ruleset", "rule", "table"] {
        for (id, _) in p.all(k) {
            if !c.visited.contains(id) {
                let mut b = Proof::new();
                c.calls.clear();
                c.vars.clone_from(&declared);
                match k {
                    "rule" => c.rule(id, &mut b)?,
                    "table" => c.table(id, &mut b)?,
                    "ruleset" => c.ruleset(id, &mut b)?,
                    _ => c.pipeline(id, &mut b)?,
                }
            }
        }
    }
    Ok(())
}
