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
        let get = |k: &str, x: &str| {
            g.reference(f, k, x)
                .map_err(|e| e.at(f, g.expansion.path(kind, id, &format!("/{kind}/{id}"))))
        };
        match kind.as_str() {
            "registry" => {
                for row in items(&p.registry) {
                    get("pipeline", text(&row["pipeline"]))?;
                }
            }
            "ruleset" => {
                for name in items(&p.get(kind, id)?["rules"]) {
                    get("rule", text(name))?;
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
                            .at(f, &path));
                        }
                        let decl = g
                            .reference(f, "action", action)
                            .map_err(|e| e.at(f, &path))?;
                        if pairs(&decl["params"]).count() != pairs(&intent["params"]).count()
                            || pairs(&decl["params"])
                                .any(|(k, _)| intent["params"].get(k).is_none())
                        {
                            return Err(bad(&format!(
                                "expected exactly the parameters of Action {action}"
                            ))
                            .at(f, &path));
                        }
                    }
                }
                for s in items(&p.get(kind, id)?["step"]) {
                    let k = step_kind(s)?;
                    if matches!(k, "parallel" | "service") {
                        let calls = if k == "parallel" {
                            items(&s[k])
                        } else {
                            std::slice::from_ref(s)
                        };
                        for member in calls {
                            let (service, operation) = service_target(member)?;
                            let decl = get("service", service)?;
                            let op = decl["operations"].get(operation).ok_or_else(|| {
                                err(
                                    "E_UNRESOLVED_REFERENCE",
                                    format!("unknown Service operation {service}.{operation}"),
                                )
                                .at(f, "/pipeline/step")
                            })?;
                            if k == "parallel" && op["read_only"] != true {
                                return Err(bad("parallel requires read_only operations")
                                    .at(f, "/pipeline/step/parallel"));
                            }
                        }
                    } else if k != "router" {
                        let target = get(k, text(&s[k]))?;
                        if k == "pipeline"
                            && items(&target["decision"])
                                .iter()
                                .any(|r| !items(&r["results"]["actions"]).is_empty())
                        {
                            return Err(bad("a called Pipeline cannot emit Actions")
                                .at(f, "/pipeline/step"));
                        }
                    }
                }
            }
            "model" => {
                for (_, path) in pairs(&p.get(kind, id)?["params"]) {
                    let parts: Vec<_> = text(path).split('.').collect();
                    match parts.as_slice() {
                        ["feature", name] => {
                            get("feature", name)?;
                        }
                        ["model", name, field] => {
                            if get("model", name)?["fields"].get(*field).is_none() {
                                return Err(invalid(text(path)).at(
                                    f,
                                    &format!("{}/params", g.expansion.path(kind, id, "/model")),
                                ));
                            }
                        }
                        ["facts", ..] => (),
                        _ => return Err(invalid(text(path))),
                    }
                }
            }
            "feature" => {
                for dep in items(&p.get(kind, id)?["dependencies"]) {
                    get("feature", text(dep))?;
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
            "table" => *nodes += items(&p.get("table", text(&s["table"]))?["row"]).len(),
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
    queries: BTreeMap<String, std::sync::Arc<FeatureQuery>>,
    tables: BTreeMap<String, Vec<V>>,
    steps: BTreeMap<String, StepPlan>,
    expr: BTreeMap<String, E>,
    tpl: BTreeMap<String, Vec<Part>>,
    patterns: BTreeMap<String, regex::Regex>,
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
                } else if matches!(k, "feature" | "model" | "state" | "graph" | "list") {
                    let name = if k == "list" {
                        a[1..].join(".")
                    } else {
                        a.get(1).cloned().unwrap_or_default()
                    };
                    g.reference(f, k, &name)?;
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
            E::Literal(v) if formula.is_some() && !v.is_number() => {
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
    fn condition(&mut self, g: &Graph, f: &str, v: &V) -> Result<()> {
        if let Some(s) = v.as_str() {
            self.expr(g, f, s)?
        } else {
            for (_, xs) in pairs(v) {
                for x in items(xs) {
                    self.condition(g, f, x)?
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
    fn object(&mut self, g: &Graph, f: &str, x: &V) -> Result<()> {
        self.condition(g, f, &x["when"])?;
        for key in ["set", "params"] {
            for (_, v) in pairs(&x[key]) {
                self.value(g, f, v)?
            }
        }
        if let Some(v) = x.get("value") {
            self.value(g, f, v)?
        }
        for key in ["decision", "conclusion", "route"] {
            let rows = items(&x[key]);
            for (i, row) in rows.iter().enumerate() {
                if (row["default"] == true) != (i + 1 == rows.len()) {
                    return Err(bad("require one final default"));
                }
                self.condition(g, f, &row["when"])?;
                let mut codes = BTreeSet::new();
                for r in items(&row["results"]["reasons"]) {
                    if !codes.insert(text(&r["code"])) {
                        return Err(bad("duplicate reason code"));
                    }
                }
                for intent in items(&row["results"]["actions"]) {
                    for (_, v) in pairs(&intent["params"]) {
                        self.value(g, f, v)?
                    }
                }
                for (_, v) in pairs(&row["results"]["set"]) {
                    self.value(g, f, v)?
                }
            }
        }
        for step in items(&x["step"]).iter().chain(items(&x["parallel"])) {
            self.object(g, f, step)?
        }
        Ok(())
    }
    // Lower positional cells once. Retain the original resource for SDK inspection.
    fn table(&mut self, g: &Graph, f: &str, id: &str, v: &V) -> Result<()> {
        let columns = items(&v["columns"]);
        let rows = items(&v["row"]);
        let mut used = BTreeSet::new();
        let mut compiled = Vec::new();
        let mut bytes = 0usize;
        for (i, row) in rows.iter().enumerate() {
            let mut out = row.clone();
            if (row["default"] == true) != (i + 1 == rows.len()) {
                return Err(bad("table requires one final default"));
            }
            if let Some(cells) = row.get("conditions") {
                if items(cells).len() != columns.len() {
                    return Err(bad("expected one condition per table column"));
                }
                let mut all = Vec::new();
                for (col, cell) in columns.iter().zip(items(cells)) {
                    if cell == "*" {
                        continue;
                    }
                    bytes += text(col).len() + text(cell).len() + 1;
                    if bytes > 1 << 20 {
                        return Err(err(
                            "E_IMPORT_LIMIT",
                            "expanded table conditions exceed 1 MiB",
                        ));
                    }
                    let test = format!("{} {}", text(col), text(cell));
                    let ast = ExpressionParser::parse(&test)?;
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
                        return Err(bad("expected a table comparison with a scalar literal"));
                    }
                    self.collect(g, f, &ast, None)?;
                    self.expr.insert(test.clone(), ast);
                    used.insert(text(col));
                    all.push(test);
                }
                if all.is_empty() {
                    return Err(bad("use default for an unconditional row"));
                }
                out.as_object_mut().unwrap().remove("conditions");
                out["when"] = if all.len() == 1 {
                    json!(all[0])
                } else {
                    json!({"all":all})
                };
            }
            self.object(g, f, row)?;
            compiled.push(out);
        }
        if used.len() != columns.len() {
            return Err(bad("unused table column"));
        }
        self.tables.insert(id.into(), compiled);
        Ok(())
    }
    fn resource(&mut self, g: &Graph, f: &str, k: &str, id: &str, v: &V) -> Result<()> {
        match k {
            "table" => self.table(g, f, id, v)?,
            "pipeline" | "rule" | "ruleset" => {
                self.object(g, f, v)?;
                if k == "pipeline" {
                    self.steps.insert(id.to_owned(), steps(v)?);
                    expansion(&g.program, id, 1, &mut 0)?
                }
            }
            "service" => {
                for (operation, op) in pairs(&v["operations"]) {
                    let base = g.expansion.operation_path(id, operation);
                    for (key, value) in pairs(&op["params"]) {
                        self.value(g, f, value)
                            .map_err(|e| e.at(f, &format!("{base}/params/{key}")))?;
                    }
                    let r = &op["response"];
                    let fb = &r["fallback"];
                    let fb = if fb.get("on").is_some() {
                        &fb["value"]
                    } else {
                        fb
                    };
                    if pairs(&r["fields"]).next().is_some()
                        && !fb.is_null()
                        && (pairs(&r["fields"]).count() != pairs(fb).count()
                            || pairs(&r["fields"]).any(|(k, _)| fb.get(k).is_none()))
                    {
                        return Err(bad("fallback keys differ from fields")
                            .at(f, &format!("{base}/response/fallback")));
                    }
                    if let Some(fields) = r.get("fields") {
                        if !fb.is_null()
                            && pairs(fields).any(|(k, t)| !matches_type(&fb[k], text(t)))
                        {
                            return Err(bad("Service fallback field type mismatch")
                                .at(f, &format!("{base}/response/fallback")));
                        }
                    }
                }
            }
            "feature" => {
                let mut deps: Vec<_> = items(&v["dependencies"])
                    .iter()
                    .map(|v| text(v).to_string())
                    .collect();
                if let Some(s) = v["expression"].as_str() {
                    let ast = ExpressionParser::parse(s)?;
                    self.collect(g, f, &ast, Some(&mut deps))?;
                    self.expr.insert(s.into(), ast);
                }
                let mut seen = BTreeSet::new();
                deps.retain(|d| seen.insert(d.clone()));
                self.deps.insert(id.into(), deps);
                let window = v["window"].as_str().map(window_seconds).transpose()?;
                let mut predicates = Vec::new();
                let q = v["lookup"].get("key").unwrap_or(&v["lookup"]["by"]);
                if q.is_object() && v["lookup"]["field"].is_null() && id.len() > 63 {
                    return Err(bad("SQL field exceeds 63 bytes"));
                }
                self.value(g, f, &v["dimension_value"])?;
                self.value(g, f, q)?;
                for (_, x) in pairs(q) {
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
                            timestamp: v["timestamp_field"]
                                .as_str()
                                .unwrap_or("event_timestamp")
                                .into(),
                            window_seconds: window,
                            method: text(&v["method"]).into(),
                            field: v["field"].as_str().map(str::to_owned),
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
    let mut c = Code::default();
    let registry = &g.program.origins[&("registry".into(), String::new())];
    for (i, row) in items(&g.program.registry).iter().enumerate() {
        c.condition(g, "", &row["when"])
            .map_err(|e| e.at(registry, &format!("/registry/{i}/when")))?;
    }
    for ((k, id), f) in &g.program.origins {
        if k != "registry" {
            c.resource(g, f, k, id, g.program.get(k, id)?)
                .map_err(|e| e.at(f, g.expansion.path(k, id, &format!("/{k}/{id}"))))?
        }
    }
    let p = &mut g.program;
    p.table_rows = c.tables;
    p.steps = c.steps;
    p.expressions = c.expr;
    p.queries = c.queries;
    p.templates = c.tpl;
    p.patterns = c.patterns;
    p.dependencies = c.deps;
    for id in p.all("model").map(|(k, _)| k.clone()).collect::<Vec<_>>() {
        let mut plan = Vec::new();
        model_order(p, &id, &mut BTreeSet::new(), &mut plan).map_err(|e| {
            e.at(
                &p.origins[&("model".into(), id.clone())],
                &format!("{}/params", g.expansion.path("model", &id, "/model")),
            )
        })?;
        p.model_plans.insert(id, plan);
    }
    super::flow::verify(p, &g.expansion)
}
fn model_order(
    p: &Program,
    id: &str,
    active: &mut BTreeSet<String>,
    plan: &mut Vec<String>,
) -> Result<()> {
    if plan.iter().any(|x| x == id) {
        return Ok(());
    }
    if !active.insert(id.into()) {
        return Err(graph("cyclic Model dependencies"));
    }
    if active.len() + plan.len() > 128 {
        return Err(graph("Model plan exceeds 128 nodes"));
    }
    for (_, v) in pairs(&p.get("model", id)?["params"]) {
        if let Some(tail) = text(v).strip_prefix("model.") {
            model_order(p, tail.split('.').next().unwrap(), active, plan)?;
        }
    }
    active.remove(id);
    plan.push(id.into());
    Ok(())
}
