use super::*;
use Expression as E;
use Operator as Op;
pub(crate) fn graph(msg: &str) -> Error {
    err("E_INVALID_GRAPH", msg)
}
pub(crate) fn bad(msg: &str) -> Error {
    err("E_INVALID_STRUCTURE", msg)
}
pub(crate) fn invalid(msg: &str) -> Error {
    err("E_INVALID_REF", msg)
}
pub(crate) fn ty(msg: &str) -> Error {
    err("E_TYPE", msg)
}
pub fn link(g: &Graph) -> Result<()> {
    let p = &g.program;
    for ((kind, id), f) in &p.origins {
        let get = |k: &str, x: &str, path: &str| {
            g.reference(f, k, x)
                .map_err(|e| p.locate_source(e.stage("resolve"), kind, id, path))
        };
        match kind.as_str() {
            "registry" => {
                for (i, row) in items(&p.registry).iter().enumerate() {
                    get(
                        "pipeline",
                        text(&row["pipeline"]),
                        &format!("/{i}/pipeline"),
                    )?;
                }
            }
            "ruleset" => {
                for (i, name) in items(&p.get(kind, id)?["rules"]).iter().enumerate() {
                    get("rule", text(name), &format!("/rules/{i}"))?;
                }
            }
            "pipeline" => {
                for (i, row) in items(&p.get(kind, id)?["decision"]).iter().enumerate() {
                    let mut seen = BTreeSet::new();
                    for (j, intent) in items(&row["results"]["actions"]).iter().enumerate() {
                        let path = format!("/pipeline/decision/{i}/results/actions/{j}");
                        let action = text(&intent["action"]);
                        if !seen.insert(action) {
                            return Err(err(
                                "E_DUPLICATE_ID",
                                format!("duplicate Action {action}"),
                            )
                            .stage("resolve")
                            .at(f, &path));
                        }
                        if intent.get("to").is_some() || pairs(&intent["params"]).next().is_none() {
                            if p.get("action", action).is_ok() {
                                return Err(bad("conflict with typed return Action")
                                    .stage("resolve")
                                    .at(f, &path));
                            }
                            continue;
                        }
                        let decl = get(
                            "action",
                            action,
                            &format!("/decision/{i}/results/actions/{j}/action"),
                        )?;
                        if pairs(&decl["params"]).count() != pairs(&intent["params"]).count()
                            || pairs(&decl["params"])
                                .any(|(k, _)| intent["params"].get(k).is_none())
                        {
                            return Err(bad(&format!(
                                "expected exactly the parameters of Action {action}"
                            ))
                            .stage("resolve")
                            .at(f, &path));
                        }
                    }
                }
                for (i, s) in items(&p.get(kind, id)?["step"]).iter().enumerate() {
                    let k = step_kind(s)?;
                    if !matches!(k, "parallel" | "service" | "model" | "graph" | "router") {
                        let target = get(k, text(&s[k]), &format!("/step/{i}/{k}"))?;
                        if k == "pipeline"
                            && items(&target["decision"])
                                .iter()
                                .any(|r| !items(&r["results"]["actions"]).is_empty())
                        {
                            return Err(bad("a called Pipeline cannot emit Actions")
                                .stage("resolve")
                                .at(f, "/pipeline/step"));
                        }
                    }
                }
            }
            "feature" => {
                for (i, dep) in items(&p.get(kind, id)?["dependencies"]).iter().enumerate() {
                    get("feature", text(dep), &format!("/dependencies/{i}"))?;
                }
            }
            _ => (),
        }
    }
    Ok(())
}
fn steps(v: &V) -> Result<StepPlan> {
    let rows = items(&v["step"]);
    let mut offsets = BTreeMap::new();
    for (i, s) in rows.iter().enumerate() {
        if offsets.insert(text(&s["id"]).to_owned(), i).is_some() {
            return Err(graph("duplicate step"));
        }
    }
    let mut children = BTreeSet::new();
    for member in rows.iter().flat_map(|s| items(&s["parallel"])) {
        let id = text(&member["id"]);
        if offsets.contains_key(id) || !children.insert(id) {
            return Err(graph("duplicate parallel member or step id"));
        }
    }
    for step in rows {
        if text(&step["output"])
            .strip_prefix("service.")
            .is_some_and(|id| children.contains(id))
        {
            return Err(graph("reserved parallel output"));
        }
    }
    let mut incoming = BTreeMap::new();
    let mut edges = BTreeMap::new();
    for s in rows {
        let id = text(&s["id"]);
        let targets = if s.get("route").is_some() {
            items(&s["route"])
                .iter()
                .map(|r| text(&r["next"]))
                .collect()
        } else {
            vec![text(&s["next"])]
        };
        for &t in &targets {
            if t != "end" && !offsets.contains_key(t) {
                return Err(graph("missing step target"));
            }
            *incoming.entry(t).or_insert(0usize) += 1;
        }
        edges.insert(id, targets);
    }
    let mut queue: Vec<_> = offsets
        .keys()
        .map(String::as_str)
        .filter(|id| !incoming.contains_key(id))
        .collect();
    if !rows.is_empty() && queue.len() != 1 {
        return Err(graph("expected exactly one step with no incoming edges"));
    }
    let mut order = Vec::new();
    while let Some(id) = queue.pop() {
        order.push(offsets[id]);
        for &t in &edges[id] {
            let n = incoming.get_mut(t).unwrap();
            *n -= 1;
            if *n == 0 && t != "end" {
                queue.push(t)
            }
        }
    }
    if order.len() != rows.len() {
        return Err(graph("cycle or unreachable step"));
    }
    Ok(StepPlan { offsets, order })
}
fn expansion(p: &Program, id: &str, depth: u32, nodes: &mut usize) -> Result<()> {
    if depth > 16 {
        return Err(graph("recursive or deep Pipeline calls"));
    }
    let q = p.get("pipeline", id)?;
    *nodes += 1 + items(&q["step"]).len();
    for s in items(&q["step"]) {
        match step_kind(s)? {
            "pipeline" => expansion(p, text(&s["pipeline"]), depth + 1, nodes)?,
            "ruleset" => {
                *nodes += 1 + items(&p.get("ruleset", text(&s["ruleset"]))?["rules"]).len()
            }
            "rule" => *nodes += 1,
            "table" => *nodes += items(&p.get("table", text(&s["table"]))?["rows"]).len() + 1,
            "parallel" => *nodes += items(&s["parallel"]).len(),
            _ => (),
        }
        if *nodes > 4096 {
            return Err(graph("expanded graph exceeds 4096 nodes"));
        }
    }
    Ok(())
}
#[derive(Default)]
struct Code {
    visibility: BTreeMap<String, String>,
    queries: BTreeMap<String, std::sync::Arc<FeatureQuery>>,
    tables: BTreeMap<String, Vec<V>>,
    steps: BTreeMap<String, StepPlan>,
    expr: BTreeMap<String, E>,
    tpl: BTreeMap<String, Vec<Part>>,
    patterns: BTreeMap<String, regex::Regex>,
    lists: BTreeSet<String>,
    deps: BTreeMap<String, Vec<String>>,
}
impl Code {
    fn collect(
        &mut self,
        g: &Graph,
        f: &str,
        e: &E,
        mut formula: Option<&mut Vec<String>>,
    ) -> Result<()> {
        match e {
            E::FieldAccess(a) => {
                let k = a[0].as_str();
                // Registry expressions have no resource scope, even in unreachable rows.
                if f.is_empty() && k != "facts" {
                    return Err(invalid(&a.join(".")));
                }
                // Resolve fact names even in defaults overridden at every call site.
                if k == "facts" && a.len() > 1 {
                    let mut field = &g.program.input;
                    for (i, part) in a[1..].iter().enumerate() {
                        if part.starts_with('[') && field["type"] == "ARRAY" && i + 2 == a.len() {
                            break;
                        }
                        field = field["fields"]
                            .get(part)
                            .ok_or_else(|| invalid(&a.join(".")))?;
                    }
                }
                if let Some(ds) = formula {
                    if k == "facts" && a.len() > 1 {
                        return Ok(());
                    }
                    if a.len() != 1 && !(k == "feature" && a.len() == 2) {
                        return Err(invalid("invalid formula reference"));
                    }
                    let name = a.last().unwrap();
                    g.reference(f, "feature", name)?;
                    ds.push(name.clone());
                } else if k == "list" && a.len() > 1 {
                    self.lists.insert(a[1..].join("."));
                } else if matches!(k, "feature" | "state") {
                    g.reference(f, k, a.get(1).map(String::as_str).unwrap_or(""))?;
                }
            }
            E::Binary(l, op, r) => {
                if formula.is_some()
                    && !matches!(op, Op::Add | Op::Sub | Op::Div | Op::Mod | Op::Mul)
                {
                    return Err(ty("arithmetic required"));
                }
                self.collect(g, f, l, formula.as_deref_mut())?;
                self.collect(g, f, r, formula)?;
                if *op == Op::Regex {
                    let E::Literal(V::String(s)) = r.as_ref() else {
                        return Err(err("E_INVALID_REGEX", "literal pattern required"));
                    };
                    self.patterns.insert(s.clone(), compile_regex(s)?);
                }
            }
            E::Call(name, args) => {
                let function = Builtin::resolve(name, args.len())?;
                if formula.is_some() && !function.numeric() {
                    return Err(invalid(
                        "only numeric functions are allowed in Feature formulas",
                    ));
                }
                for x in args {
                    self.collect(g, f, x, formula.as_deref_mut())?
                }
            }
            E::Unary(op, x) => {
                if formula.is_some() && *op != UnaryOperator::Negate {
                    return Err(ty("arithmetic required"));
                }
                self.collect(g, f, x, formula)?
            }
            E::Literal(v) if formula.is_some() && !v.is_number() && !v.is_null() => {
                return Err(ty("numeric literal required"))
            }
            _ => (),
        }
        Ok(())
    }
    fn expr(&mut self, g: &Graph, f: &str, s: &str) -> Result<()> {
        let ast = ExpressionParser::parse(s)?;
        self.collect(g, f, &ast, None)?;
        self.expr.insert(s.into(), ast);
        Ok(())
    }
    fn condition(
        &mut self,
        g: &Graph,
        f: &str,
        v: &V,
        (kind, id, path): (&str, &str, &str),
    ) -> Result<()> {
        if let Some(s) = v.as_str() {
            self.expr(g, f, s)
                .map_err(|e| g.program.locate_source(e, kind, id, path))?
        } else {
            for (k, xs) in pairs(v) {
                for (i, x) in items(xs).iter().enumerate() {
                    self.condition(g, f, x, (kind, id, &format!("{path}/{k}/{i}")))?
                }
            }
        }
        Ok(())
    }
    fn value(&mut self, g: &Graph, f: &str, v: &V) -> Result<()> {
        if let Some(s) = v.as_str() {
            let parts = template(s)?;
            for part in &parts {
                if let Part::Expr(x) = part {
                    self.expr(g, f, x)?
                }
            }
            self.tpl.insert(s.into(), parts);
        }
        if v.is_number() && !matches_type(v, "NUMBER") {
            return Err(ty("unsafe integer"));
        }
        Ok(())
    }
    fn object(
        &mut self,
        g: &Graph,
        f: &str,
        x: &V,
        (kind, id, path): (&str, &str, &str),
    ) -> Result<()> {
        let locate = |e: Error, p: &str| g.program.locate_source(e, kind, id, p);
        self.condition(g, f, &x["when"], (kind, id, &format!("{path}/when")))?;
        for key in ["set", "params"] {
            for (name, v) in pairs(&x[key]) {
                self.value(g, f, v)
                    .map_err(|e| locate(e, &format!("{path}/{key}/{name}")))?
            }
        }
        if let Some(v) = x.get("value") {
            self.value(g, f, v)
                .map_err(|e| locate(e, &format!("{path}/value")))?
        }
        for key in ["decision", "conclusion", "route"] {
            let rows = items(&x[key]);
            for (i, row) in rows.iter().enumerate() {
                if (row["default"] == true) != (i + 1 == rows.len()) {
                    return Err(bad("require one final default"));
                }
                let row_path = format!("{path}/{key}/{i}");
                self.condition(g, f, &row["when"], (kind, id, &format!("{row_path}/when")))?;
                let mut codes = BTreeSet::new();
                for (j, r) in items(&row["results"]["reasons"]).iter().enumerate() {
                    let code = text(&r["code"]);
                    if !codes.insert(code) {
                        return Err(bad("duplicate reason code"));
                    }
                    let visibility = text(&r["visibility"]);
                    if self
                        .visibility
                        .entry(code.into())
                        .or_insert_with(|| visibility.into())
                        != visibility
                    {
                        return Err(locate(
                            bad("conflicting reason visibility"),
                            &format!("{row_path}/results/reasons/{j}/visibility"),
                        ));
                    }
                }
                for (j, intent) in items(&row["results"]["actions"]).iter().enumerate() {
                    for (name, v) in pairs(&intent["params"]) {
                        self.value(g, f, v).map_err(|e| {
                            locate(e, &format!("{row_path}/results/actions/{j}/params/{name}"))
                        })?
                    }
                }
                for (name, v) in pairs(&row["results"]["set"]) {
                    self.value(g, f, v)
                        .map_err(|e| locate(e, &format!("{row_path}/results/set/{name}")))?
                }
            }
        }
        for key in ["step", "parallel"] {
            for (i, step) in items(&x[key]).iter().enumerate() {
                self.object(g, f, step, (kind, id, &format!("{path}/{key}/{i}")))?
            }
        }
        Ok(())
    }
    fn table_output(
        &mut self,
        g: &Graph,
        f: &str,
        row: &mut V,
        key: &str,
        value: &V,
    ) -> Result<()> {
        if key == "signal" {
            row["signal"] = value.clone();
        } else if !value.is_object() {
            // The only legal object cell is {skip: true}. Omit it from the
            // write set so execution and presence proofs see the same writes.
            self.value(g, f, value)?;
            row["set"][key] = value.clone();
        }
        Ok(())
    }
    // Lower positional cells once. Retain the original resource for SDK inspection.
    fn table(&mut self, g: &Graph, f: &str, id: &str, v: &V) -> Result<()> {
        let inputs = items(&v["inputs"]);
        let outputs = items(&v["outputs"]);
        let rows = items(&v["rows"]);
        let mut compiled = Vec::with_capacity(rows.len() + 1);
        for (i, row) in rows.iter().enumerate() {
            let (tests, values) = items(row).split_at(inputs.len());
            let mut all = Vec::new();
            for (j, (col, cell)) in inputs.iter().zip(tests).enumerate() {
                if cell == "*" {
                    continue;
                }
                let path = format!("/rows/{i}/{j}");
                let locate = |e| g.program.locate_source(e, "table", id, &path);
                let test = format!("{} {}", text(col), text(cell));
                let ast = ExpressionParser::parse(&test).map_err(locate)?;
                let valid = match &ast {
                    E::Binary(l, Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge, r) => {
                        let literal = match r.as_ref() {
                            E::Literal(value) => !value.is_array() && !value.is_object(),
                            E::Unary(UnaryOperator::Negate, n) => {
                                matches!(**n, E::Literal(ref v) if v.is_number())
                            }
                            _ => false,
                        };
                        literal
                            && matches!(l.as_ref(), E::FieldAccess(path) if path.join(".") == text(col))
                    }
                    _ => false,
                };
                if !valid {
                    return Err(locate(bad(
                        "expected a table comparison with a scalar literal",
                    )));
                }
                self.collect(g, f, &ast, None).map_err(locate)?;
                self.expr.insert(test.clone(), ast);
                all.push(test);
            }
            let mut out = json!({});
            out["when"] = if all.len() == 1 {
                json!(all[0])
            } else {
                json!({"all":all})
            };
            for (j, (name, value)) in outputs.iter().zip(values).enumerate() {
                self.table_output(g, f, &mut out, text(name), value)
                    .map_err(|e| {
                        g.program.locate_source(
                            e,
                            "table",
                            id,
                            &format!("/rows/{i}/{}", inputs.len() + j),
                        )
                    })?;
            }
            out.sort_all_objects();
            compiled.push(out);
        }
        let mut fallback = json!({"default":true});
        for (key, value) in pairs(&v["default"]) {
            self.table_output(g, f, &mut fallback, key, value)
                .map_err(|e| {
                    g.program
                        .locate_source(e, "table", id, &format!("/default/{key}"))
                })?;
        }
        fallback.sort_all_objects();
        compiled.push(fallback);
        self.tables.insert(id.into(), compiled);
        Ok(())
    }
    fn resource(&mut self, g: &Graph, f: &str, k: &str, id: &str, v: &V) -> Result<()> {
        match k {
            "table" => self.table(g, f, id, v)?,
            "rule" | "pipeline" | "ruleset" => {
                self.object(g, f, v, (k, id, ""))?;
                if k == "pipeline" {
                    self.steps.insert(id.to_owned(), steps(v)?);
                    expansion(&g.program, id, 1, &mut 0)?
                }
            }
            "feature" => {
                let mut deps: Vec<_> = items(&v["dependencies"])
                    .iter()
                    .map(|v| text(v).to_string())
                    .collect();
                if let Some(s) = v["expression"].as_str() {
                    let locate = |e| g.program.locate_source(e, k, id, "/expression");
                    let ast = ExpressionParser::parse(s).map_err(locate)?;
                    self.collect(g, f, &ast, Some(&mut deps)).map_err(locate)?;
                    self.expr.insert(s.into(), ast);
                }
                let mut seen = BTreeSet::new();
                deps.retain(|d| seen.insert(d.clone()));
                self.deps.insert(id.into(), deps);
                let window = v["window"].as_str().map(window_seconds).transpose()?;
                let mut predicates = Vec::new();
                self.value(g, f, &v["dimension_value"])?;
                for (_, x) in pairs(&v["lookup"]["equals"]) {
                    self.value(g, f, x)?
                }
                for filter in filters(v) {
                    let s = text(filter);
                    let e = ExpressionParser::predicate(s)?;
                    let E::Binary(l, op, r) = &e else {
                        return Err(invalid("invalid row predicate"));
                    };
                    let E::FieldAccess(path) = &**l else {
                        return Err(invalid("invalid row field"));
                    };
                    if !matches!(
                        op,
                        Op::Eq | Op::Ne | Op::Gt | Op::Ge | Op::Lt | Op::Le | Op::In | Op::NotIn
                    ) && !(v["type"] == "AGGREGATION"
                        && matches!(
                            op,
                            Op::Contains
                                | Op::NotContains
                                | Op::StartsWith
                                | Op::EndsWith
                                | Op::Regex
                        ))
                    {
                        return Err(invalid("invalid row filter"));
                    }
                    let negative = matches!(&**r, E::Unary(UnaryOperator::Negate, n)
                        if matches!(&**n, E::Literal(v) if v.is_number()));
                    if !negative
                        && !matches!(**r, E::Literal(_))
                        && !matches!(&**r,E::FieldAccess(a) if a[0]=="facts")
                    {
                        return Err(invalid("invalid predicate operand"));
                    }
                    if *op == Op::Regex {
                        if let E::Literal(V::String(pattern)) = &**r {
                            compile_regex(pattern)?;
                        }
                    }
                    predicates.push(RowPredicate {
                        path: path.clone(),
                        op: *op,
                        operand: (**r).clone(),
                    });
                    self.expr.insert(s.into(), e);
                }
                if matches!(text(&v["type"]), "AGGREGATION" | "TEMPORAL") {
                    self.queries.insert(
                        id.into(),
                        FeatureQuery {
                            entity: text(&v["from"]).into(),
                            dimension: text(&v["dimension"]).into(),
                            window_seconds: window,
                            method: text(&v["method"]).into(),
                            field: v["field"]
                                .as_str()
                                .filter(|_| v["method"] != "COUNT")
                                .map(str::to_owned),
                            predicates,
                        }
                        .into(),
                    );
                }
            }
            _ => (),
        }
        Ok(())
    }
}
pub fn compile(g: &mut Graph) -> Result<()> {
    // A host can enable serde_json/preserve_order via Cargo feature unification.
    // Canonicalize computed maps once, including nested results and Action params.
    for resource in g
        .program
        .resources
        .values_mut()
        .flat_map(|defs| defs.values_mut())
    {
        resource.sort_all_objects();
    }
    let mut c = Code::default();
    for (i, row) in items(&g.program.registry).iter().enumerate() {
        c.condition(g, "", &row["when"], ("registry", "", &format!("/{i}/when")))?;
    }
    for ((k, id), f) in &g.program.origins {
        if k != "registry" {
            c.resource(g, f, k, id, g.program.get(k, id)?)
                .map_err(|e| e.at(f, g.expansion.path(k, id, &format!("/{k}/{id}"))))?
        }
    }
    let p = &mut g.program;
    // Index direct references by asset, independently of local step IDs.
    let mut direct = BTreeMap::<String, BTreeMap<String, V>>::new();
    for id in c.lists {
        direct
            .entry("list".into())
            .or_default()
            .insert(id.clone(), json!({"from":id}));
    }
    for (step, _) in p.external_calls() {
        let kind = step_kind(step)?;
        if kind != "service" {
            let id = text(&step[kind]);
            direct
                .entry(kind.into())
                .or_default()
                .insert(id.into(), json!({"from":id}));
        }
    }
    // The host routes returned intents by ID. Never permit ambiguous destinations.
    for (_, pipe) in p.all("pipeline") {
        for row in items(&pipe["decision"]) {
            for intent in items(&row["results"]["actions"]) {
                let id = text(&intent["action"]);
                if p.get("action", id).is_ok() {
                    continue;
                }
                let mut d = json!({"id":id});
                if let Some(to) = intent.get("to") {
                    d["to"] = to.clone();
                }
                let prev = direct
                    .entry("action".into())
                    .or_default()
                    .entry(id.into())
                    .or_insert(d.clone());
                if prev != &d {
                    return Err(bad(&format!("inconsistent destination for Action {id}")));
                }
            }
        }
    }
    for (kind, defs) in direct {
        p.resources.entry(kind).or_default().extend(defs);
    }

    let mut services = BTreeMap::<String, V>::new();
    for (call, parallel) in p.service_calls() {
        let (id, op) = service_target(call)?;
        let entry = services
            .entry(id.into())
            .or_insert_with(|| json!({"from":id,"operations":{}}));
        let operation = &mut entry["operations"][op];
        if operation.is_null() {
            *operation = json!({});
        }
        if parallel {
            operation["parallel"] = json!(true);
        }
    }
    if !services.is_empty() {
        p.resources.insert("service".into(), services);
    }
    p.table_rows = c.tables;
    p.steps = c.steps;
    p.expressions = c.expr;
    p.queries = c.queries;
    p.templates = c.tpl;
    p.patterns = c.patterns;
    p.dependencies = c.deps;
    let verified = super::flow::verify(p, None)?;
    p.step_scopes = verified.scopes;
    p.feature_types = verified.feature_types;
    p.types.variables = verified.variables;
    p.nullable_features = verified.nullable_features;
    p.warnings.extend(verified.warnings);
    Ok(())
}
