use super::*;
use codel_compiler::ContractTypes;
use codel_lang::{pairs, scalar_type, Expression, Part};

impl ResourceCatalog {
    pub fn check(&self, p: &Program, required: &BTreeMap<(String, String), bool>) -> Result<()> {
        self.checked_feature_types(p, required).map(drop)
    }

    /// Validate an offline policy and return its catalog-specific Feature types.
    pub fn checked_feature_types(
        &self,
        p: &Program,
        required: &BTreeMap<(String, String), bool>,
    ) -> Result<BTreeMap<String, String>> {
        self.validate_for(p, required, None)
    }
    // Live activation has separate custom routes and an opt-in delivery phase.
    pub(crate) fn validate_for(
        &self,
        p: &Program,
        required: &BTreeMap<(String, String), bool>,
        live: Option<&RuntimeConfig>,
    ) -> Result<BTreeMap<String, String>> {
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
        for (step, parallel) in p.service_calls() {
            let (id, op) = service_target(step)?;
            if skip(id) || !required.contains_key(&("service".into(), id.to_owned())) {
                continue;
            }
            let info = self.find(id, Service)?;
            let label = format!("{id}.{op}");
            let signature = info["operations"]
                .get(op)
                .ok_or_else(|| err("E_BINDING", format!("catalog lacks operation {label}")))?;
            if parallel && signature["read_only"] != true {
                return Err(mismatch(&label, "parallel requires a read-only operation"));
            }
            let args = &signature["params"];
            check_names(&label, args, pairs(&step["params"]).map(|(k, _)| k))?;
            let key = (id.to_owned(), op.to_owned());
            types.params.insert(key.clone(), field_types(args));
            types
                .responses
                .insert(key, field_types(&signature["response"]));
        }
        for (step, _) in p.external_calls() {
            let kind = codel_lang::step_kind(step)?;
            if kind == "service" {
                continue;
            }
            let id = text(&step[kind]);
            if skip(id) || !required.contains_key(&(kind.into(), id.into())) {
                continue;
            }
            if kind == "graph" {
                let c = self.find(id, Capability::Graph)?;
                assign(id, fact(p, text(&step["start"])), text(&c["start"]["type"]))?;
                if step["hops"].as_u64() > c["max_hops"].as_u64() {
                    return Err(mismatch(id, "unsupported traversal depth"));
                }
            } else {
                let c = self.find(id, Model)?;
                check_names(id, &c["inputs"], pairs(&step["params"]).map(|(k, _)| k))?;
                let key = (id.to_owned(), String::new());
                types.params.insert(key.clone(), field_types(&c["inputs"]));
                types.responses.insert(key, field_types(&c["outputs"]));
            }
        }
        for (_, pipeline) in p.all("pipeline") {
            for row in items(&pipeline["decision"]) {
                for intent in items(&row["results"]["actions"]) {
                    if let Some(to) = intent["to"].as_str() {
                        // A host may evaluate intents without enabling dispatch.
                        // Validate the private signature without publishing a grant.
                        let asset = match live {
                            Some(cfg) if !cfg.contracts.contains_key(to) => continue,
                            Some(cfg) if cfg.deliveries.contains_key(to) => &cfg.contracts[to],
                            _ => self.find(to, Deliver)?,
                        };
                        check_names(
                            to,
                            &asset["params"],
                            pairs(&intent["params"]).map(|(k, _)| k),
                        )?;
                        types
                            .actions
                            .insert(to.into(), field_types(&asset["params"]));
                    }
                }
            }
        }
        types.checked_feature_types(p)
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
impl RuntimeConfig {
    pub(crate) fn validate_intent(&self, to: &str, intent: &V) -> Result<()> {
        self.check_destination(to, intent)?;
        let fields = &self.contracts[to]["params"];
        for (name, v) in pairs(&intent["params"]) {
            if !codel_lang::matches_type(v, text(&fields[name]["type"])) {
                return Err(err(
                    "E_TYPE",
                    format!("invalid Action parameter {to}.{name}"),
                ));
            }
        }
        Ok(())
    }
    pub(crate) fn check_destination(&self, to: &str, decl: &V) -> Result<()> {
        let c = self
            .contracts
            .get(to)
            .ok_or_else(|| mismatch(to, "unknown Action destination"))?;
        check_names(to, &c["params"], pairs(&decl["params"]).map(|(k, _)| k))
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
            if !temporal && !contains(&query["methods"], &q.method) {
                return Err(bad("unsupported aggregate method"));
            }
            column(
                c["timestamp"]
                    .as_str()
                    .ok_or_else(|| bad("missing source timestamp"))?,
            )?;
            if let Some(field) = d["available_at_field"].as_str() {
                if !matches!(column(field)?, "INTEGER" | "STRING") {
                    return Err(bad("invalid publication timestamp type"));
                }
            }
            if let Some(field) = q.field.as_deref().filter(|_| q.method != "COUNT") {
                let ty = column(field)?;
                if !temporal && q.method != "DISTINCT" {
                    assign(&format!("{label}.{field}"), ty, "NUMBER")?;
                }
            }
            for pred in &q.predicates {
                let [field] = pred.path.as_slice() else {
                    return Err(bad("cannot traverse a scalar field"));
                };
                let ty = column(field)?;
                if matches!(
                    pred.op,
                    codel_lang::Operator::Contains | codel_lang::Operator::NotContains
                ) {
                    assign(field, ty, "STRING")?;
                }
                let check = |v: &str| {
                    if v == "null" || v == "NUMBER" && ty == "INTEGER" {
                        Ok(())
                    } else {
                        assign(&format!("{label}.{field}"), v, ty)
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
                    Expression::Unary(codel_lang::UnaryOperator::Negate, inner) => {
                        let Expression::Literal(value) = inner.as_ref() else {
                            return Err(bad("expected a numeric literal"));
                        };
                        check(scalar_type(value))?;
                    }
                    _ => return Err(bad("invalid row predicate operand")),
                }
            }
            let input = text(&c["fields"][text(&d["field"])]["type"]);
            types.features.insert(
                id.into(),
                codel_lang::aggregate_type(&q.method, input).into(),
            );
        }
        "list" => {
            types
                .lists
                .insert(id.into(), text(&c["key"]["type"]).into());
        }
        "state" => {
            let values = items(&c["value_types"]);
            let t = match d["value_type"].as_str() {
                Some(t) => t,
                None if values.len() == 1 => text(&values[0]),
                None => return Err(bad("value_type required for a multi-type State store")),
            };
            if !contains(&c["key_types"], fact(p, text(&d["key"])))
                || !contains(&c["value_types"], t)
            {
                return Err(bad("unsupported State key or value type"));
            }
            types.states.insert(id.into(), t.into());
        }
        _ => {}
    }
    Ok(())
}

// Expressions whose value is unavailable during analysis still cross a
// typed boundary before a request leaves the process.
impl RuntimeConfig {
    pub(crate) fn model_signature(&self, id: &str) -> Result<V> {
        let c = self.contracts.get(id).ok_or_else(invalid)?;
        Ok(
            json!({"from":id,"params":field_types(&c["inputs"]),"fields":field_types(&c["outputs"])}),
        )
    }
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
    pub(crate) fn check_action_params(
        &self,
        _action: &str,
        to: Option<&str>,
        params: &V,
    ) -> Result<()> {
        let Some(dest) = to else {
            return Ok(());
        };
        let Some(contract) = self.contracts.get(dest) else {
            return Ok(());
        };
        let fields = &contract["params"];
        check_names(dest, fields, pairs(params).map(|(k, _)| k))?;
        for (k, x) in pairs(params) {
            assign(
                &format!("{dest}.{k}"),
                scalar_type(x),
                text(&fields[k]["type"]),
            )?;
        }
        Ok(())
    }
}
