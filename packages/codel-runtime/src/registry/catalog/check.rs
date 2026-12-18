use super::*;
use codel_compiler::ContractTypes;
use codel_lang::{pairs, scalar_type, Expression, Part};

impl ResourceCatalog {
    pub fn check(&self, p: &Program, required: &BTreeMap<(String, String), bool>) -> Result<()> {
        self.validate_for(p, required, None)
    }
    // Live activation has separate custom routes and an opt-in delivery phase.
    pub(crate) fn validate_for(
        &self,
        p: &Program,
        required: &BTreeMap<(String, String), bool>,
        live: Option<&RuntimeConfig>,
    ) -> Result<()> {
        let mut types = ContractTypes::default();
        let skip = |id: &str| live.is_some_and(|cfg| cfg.registry.is_custom(id));
        for ((kind, id), write) in required {
            let d = p.get(kind, id)?;
            let op = match kind.as_str() {
                "feature" if d["enabled"] == false || d["type"] == "EXPRESSION" => continue,
                "feature" if d["type"] == "LOOKUP" => "lookup",
                other => other,
            };
            let source = text(&d["from"]);
            if skip(source) {
                continue;
            }
            let info = self.find(source, Capability::required(op, d)?)?;
            check_resource(info, p, op, id, d, &mut types)?;
            if *write {
                self.find(source, Write)?;
            }
        }
        for (_, pipeline) in p.all("pipeline") {
            for step in items(&pipeline["step"])
                .iter()
                .flat_map(|s| std::iter::once(s).chain(items(&s["parallel"])))
            {
                if step.get("service").is_some() {
                    let (id, op) = service_target(step)?;
                    let service = p.get("service", id)?;
                    let source = text(&service["from"]);
                    if skip(source) || !required.contains_key(&("service".into(), id.to_owned())) {
                        continue;
                    }
                    let info = self.find(source, Service)?;
                    let signature = info["operations"].get(op).ok_or_else(|| {
                        err("E_BINDING", format!("catalog lacks operation {id}.{op}"))
                    })?;
                    let decl = &service["operations"][op];
                    let mut params: Map<_> = pairs(&decl["params"])
                        .map(|(k, v)| (k.clone(), v))
                        .collect();
                    params.extend(pairs(&step["params"]).map(|(k, v)| (k.clone(), v)));
                    let label = format!("{source}.{op}");
                    let args = &signature["params"];
                    check_names(&label, args, params.keys())?;
                    let key = (id.to_owned(), op.to_owned());
                    types.params.insert(key.clone(), field_types(args));
                    let response = &signature["response"];
                    if decl["response"]["fields"].is_object() {
                        check_fields(&label, &decl["response"]["fields"], response)?;
                    }
                    types.responses.insert(key, field_types(response));
                    if decl["read_only"] == true && signature["read_only"] != true {
                        return Err(err(
                            "E_BINDING",
                            format!("catalog operation mismatch {id}.{op}"),
                        ));
                    }
                }
            }
            if live.is_some() {
                continue;
            }
            for row in items(&pipeline["decision"]) {
                for intent in items(&row["results"]["actions"]) {
                    let id = text(&intent["action"]);
                    if let Some(to) = p.get("action", id)?["to"].as_str() {
                        let asset = self.find(to, Deliver)?;
                        let params = &p.get("action", id)?["params"];
                        check_action(to, params, asset)?;
                    }
                }
            }
        }
        types.check(p)
    }
}
fn mismatch(label: &str, detail: &str) -> Error {
    err("E_BINDING", format!("{label}: {detail}"))
}
fn field_types(fields: &V) -> Map<String> {
    pairs(fields)
        .map(|(k, f)| (k.clone(), text(&f["type"]).to_owned()))
        .collect()
}
fn check_fields(id: &str, decl: &V, fields: &V) -> Result<()> {
    if pairs(decl).count() != pairs(fields).count()
        || pairs(fields).any(|(k, f)| decl[k] != f["type"])
    {
        return Err(mismatch(id, "output fields differ from contract"));
    }
    Ok(())
}
fn check_names<'a>(id: &str, fields: &V, keys: impl Iterator<Item = &'a String>) -> Result<()> {
    let names: BTreeSet<_> = keys.collect();
    for name in &names {
        if fields.get(*name).is_none() {
            return Err(mismatch(id, &format!("unknown parameter {name}")));
        }
    }
    for (k, f) in pairs(fields) {
        if f["required"] != false && !names.contains(k) {
            return Err(mismatch(id, &format!("missing parameter {k}")));
        }
    }
    Ok(())
}
fn assign(id: &str, actual: &str, want: &str) -> Result<()> {
    if actual == "?" || actual == want || actual == "INTEGER" && want == "NUMBER" {
        Ok(())
    } else {
        Err(mismatch(id, &format!("expected {want}, found {actual}")))
    }
}
fn check_action(to: &str, params: &V, c: &V) -> Result<()> {
    check_names(to, &c["params"], pairs(params).map(|(k, _)| k))?;
    for (k, t) in pairs(params) {
        assign(&format!("{to}.{k}"), text(t), text(&c["params"][k]["type"]))?;
    }
    Ok(())
}
impl RuntimeConfig {
    pub(crate) fn check_destination(&self, to: &str, decl: &V) -> Result<()> {
        let c = self
            .contracts
            .get(to)
            .ok_or_else(|| mismatch(to, "unknown Action destination"))?;
        check_action(to, &decl["params"], c)
    }
}
fn fact<'a>(p: &'a Program, path: &str) -> &'a str {
    let mut field = &p.input;
    for k in path.split('.').skip(1) {
        if k.starts_with('[') {
            return text(&field["items"]);
        }
        field = &field["fields"][k];
    }
    if field["type"] == "ARRAY" {
        text(&field["items"])
    } else {
        text(&field["type"])
    }
}
fn model_input<'a>(p: &'a Program, types: &'a ContractTypes, path: &str) -> Result<&'a str> {
    if let Some(f) = path.strip_prefix("feature.") {
        return Ok(types.features.get(f).map(String::as_str).unwrap_or("?"));
    }
    if let Some(path) = path.strip_prefix("model.") {
        let (model, field) = path.split_once('.').ok_or_else(invalid)?;
        return Ok(text(&p.get("model", model)?["fields"][field]));
    }
    Ok(fact(p, path))
}
fn template<'a>(p: &'a Program, value: &V) -> &'a str {
    if let Some([Part::Expr(s)]) = value
        .as_str()
        .and_then(|s| p.templates.get(s))
        .map(Vec::as_slice)
    {
        return fact(p, s);
    }
    scalar_type(value)
}
fn aggregate_type(c: &V, d: &V) -> &'static str {
    match text(&d["method"]) {
        "COUNT" | "DISTINCT" | "TIME_SINCE" => "INTEGER",
        "MIN" | "MAX" | "SUM" if c["fields"][text(&d["field"])]["type"] == "INTEGER" => "INTEGER",
        _ => "NUMBER",
    }
}
fn check_resource(
    c: &V,
    p: &Program,
    op: &str,
    id: &str,
    d: &V,
    types: &mut ContractTypes,
) -> Result<()> {
    let label = text(&d["from"]);
    let bad = |msg: &str| mismatch(label, msg);
    let column = |k: &str| {
        c["fields"]
            .get(k)
            .map(|f| text(&f["type"]))
            .ok_or_else(|| err("E_BINDING", format!("unknown field {label}.{k}")))
    };
    let contains = |a: &V, v: &str| items(a).iter().any(|x| x == v);
    match op {
        "lookup" => {
            let lookup = &c["lookup"];
            let equals = &d["lookup"]["equals"];
            if items(&lookup["keys"]).len() != pairs(equals).count()
                || pairs(equals).any(|(k, _)| !contains(&lookup["keys"], k))
            {
                return Err(bad("lookup.where keys differ from contract"));
            }
            let keyed = c.get("value").is_some() || c.get("format").is_some();
            for (k, x) in pairs(equals) {
                assign(
                    &format!("{label}.{k}"),
                    template(p, x),
                    if keyed { "STRING" } else { column(k)? },
                )?;
                if keyed && x == "" {
                    return Err(bad("empty lookup key"));
                }
                if keyed
                    && items(&lookup["keys"]).len() > 1
                    && x.as_str().is_some_and(|s| s.contains(':'))
                {
                    return Err(bad("composite Redis key components cannot contain ':'"));
                }
            }
            let field = d["lookup"]["field"].as_str();
            let result = match c.get("value") {
                Some(_) if field.is_some() => return Err(bad("scalar lookup takes no field")),
                Some(value) => value,
                None => {
                    let name = field.unwrap_or(id);
                    c["fields"]
                        .get(name)
                        .ok_or_else(|| bad(&format!("unknown lookup field {name}")))?
                }
            };
            types
                .features
                .insert(id.into(), text(&result["type"]).to_owned());
        }
        "feature" => {
            let q = p
                .queries
                .get(id)
                .ok_or_else(|| bad("missing feature plan"))?;
            let temporal = d["type"] == "TEMPORAL";
            let query = &c[if temporal { "temporal" } else { "aggregate" }];
            if !contains(&query["dimensions"], &q.dimension)
                && !q.predicates.iter().any(|pred| {
                    pred.equality_column()
                        .is_some_and(|key| contains(&query["dimensions"], key))
                })
            {
                return Err(bad("unsupported dimension"));
            }
            assign(
                label,
                template(p, &d["dimension_value"]),
                column(&q.dimension)?,
            )?;
            if (temporal || q.window_seconds.is_some()) && query["timestamp"] != q.timestamp {
                return Err(bad("unsupported timestamp"));
            }
            if !temporal && !contains(&query["methods"], &q.method) {
                return Err(bad("unsupported aggregate method"));
            }
            if temporal || q.window_seconds.is_some() {
                column(&q.timestamp)?;
            }
            if let Some(field) = d["available_at_field"].as_str() {
                column(field)?;
            }
            if let Some(field) = q.field.as_deref().filter(|_| q.method != "COUNT") {
                let ty = column(field)?;
                if !temporal && q.method != "DISTINCT" {
                    assign(&format!("{label}.{field}"), ty, "NUMBER")?;
                }
            }
            for pred in &q.predicates {
                let ty = column(&pred.path[0])?;
                let check = |v: &str| {
                    if v == "null" || v == "NUMBER" && ty == "INTEGER" {
                        Ok(())
                    } else {
                        assign(&format!("{label}.{}", pred.path[0]), v, ty)
                    }
                };
                match &pred.operand {
                    Expression::Literal(v) if v.is_array() => {
                        for x in items(v) {
                            check(scalar_type(x))?
                        }
                    }
                    Expression::Literal(v) => check(scalar_type(v))?,
                    Expression::FieldAccess(a) => check(fact(p, &a.join(".")))?,
                    _ => {}
                }
            }
            types
                .features
                .insert(id.into(), aggregate_type(c, d).into());
        }
        "list" => {
            if !contains(&c["match_types"], local::mode(d)) {
                return Err(bad("unsupported match_type"));
            }
            types
                .lists
                .insert(id.into(), text(&c["key"]["type"]).into());
        }
        "graph" => {
            assign(label, fact(p, text(&d["start"])), text(&c["start"]["type"]))?;
            if c["relation"] != d["relation"]
                || c["target"] != d["target"]
                || d["hops"].as_u64() > c["max_hops"].as_u64()
            {
                return Err(bad("unsupported traversal"));
            }
        }
        "state" => {
            if !contains(&c["key_types"], fact(p, text(&d["key"])))
                || !contains(&c["value_types"], text(&d["value_type"]))
            {
                return Err(bad("unsupported State key or value type"));
            }
        }
        "model" => {
            check_fields(label, &d["fields"], &c["outputs"])?;
            check_names(label, &c["inputs"], pairs(&d["params"]).map(|(k, _)| k))?;
            for (k, x) in pairs(&d["params"]) {
                let ty = model_input(p, types, text(x))?;
                assign(&format!("{label}.{k}"), ty, text(&c["inputs"][k]["type"]))?;
            }
        }
        _ => {}
    }
    Ok(())
}

// Expressions whose value is unavailable during analysis still cross a
// typed boundary before a request leaves the process.
impl RuntimeConfig {
    pub(crate) fn check_arguments(&self, call: &Call) -> Result<()> {
        let id = logical(call);
        let Some(contract) = self.contracts.get(id) else {
            return Ok(());
        };
        let (args, fields) = match call.kind.as_str() {
            "model" => (&call.args, &contract["inputs"]),
            "service" => (
                &call.args["params"],
                &contract["operations"][text(&call.args["operation"])]["params"],
            ),
            "list" => {
                return assign(id, scalar_type(&call.args), text(&contract["key"]["type"]));
            }
            _ => return Ok(()),
        };
        check_names(id, fields, pairs(args).map(|(k, _)| k))?;
        for (k, x) in pairs(args) {
            assign(
                &format!("{id}.{k}"),
                scalar_type(x),
                text(&fields[k]["type"]),
            )?;
        }
        Ok(())
    }
}
