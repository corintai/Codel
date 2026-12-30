use super::*;
use codel_compiler::ContractTypes;
use codel_lang::{pairs, scalar_type, Expression, Part};

impl ResourceCatalog {
    /// Install the same logical signatures and response projections for
    /// offline evaluation and live providers. Custom routes have no Catalog.
    pub fn bind_program(&self, original: &Program) -> Result<Program> {
        self.project_program(original, None)
    }

    pub(crate) fn project_program(
        &self,
        original: &Program,
        live: Option<&ResourceConfig>,
    ) -> Result<Program> {
        let (features, types) = self.validate_for(original, &original.requirements(), live)?;
        let skip = |id: &str| live.is_some_and(|cfg| cfg.registry.is_custom(id));
        let mut p = original.clone();
        p.feature_types = features;
        p.types = types;
        p.catalog_revision = live.is_none().then(|| self.revision().to_owned());
        p.source_timestamps.clear();
        p.source_publications.clear();
        p.row_types.clear();
        p.access_predicates.clear();
        p.feature_inputs.clear();
        for (id, query) in &p.queries {
            if p.get("feature", id)?["enabled"] == false {
                continue;
            }
            if skip(&query.entity) {
                continue;
            }
            if let Some(source) = self.describe(&query.entity) {
                if let Some(field) = &query.field {
                    if let Some(ty) = source["fields"][field]["type"].as_str() {
                        p.feature_inputs.insert(id.clone(), ty.into());
                    }
                }
                if let Some(field) = source["available_at"].as_str() {
                    p.source_publications
                        .insert(query.entity.clone(), field.into());
                }
                let decl = p.get("feature", id)?;
                let mode = if decl["type"] == "TEMPORAL" {
                    "temporal"
                } else {
                    "aggregate"
                };
                let publication = decl["available_at_field"]
                    .as_str()
                    .or(source["available_at"].as_str());
                let mut columns: codel_lang::FieldTypes = query
                    .predicates
                    .iter()
                    .filter_map(|pred| {
                        let [field] = pred.path.as_slice() else {
                            return None;
                        };
                        Some((
                            field.clone(),
                            source["fields"][field]["type"].as_str()?.to_owned(),
                        ))
                    })
                    .collect();
                for field in [
                    Some(query.dimension.as_str()),
                    source["timestamp"].as_str(),
                    publication,
                ]
                .into_iter()
                .flatten()
                {
                    if let Some(ty) = source["fields"][field]["type"].as_str() {
                        columns.insert(field.to_owned(), ty.to_owned());
                    }
                }
                if let Some(i) = query.access_predicate(|field| {
                    items(&source[mode]["dimensions"])
                        .iter()
                        .any(|v| v == field)
                }) {
                    p.access_predicates.insert(id.clone(), i);
                }
                p.row_types.insert(id.clone(), columns);
                if let Some(timestamp) = source["timestamp"].as_str() {
                    p.source_timestamps
                        .insert(query.entity.clone(), timestamp.into());
                }
            }
        }
        for (id, decl) in p.resources.get("feature").into_iter().flatten() {
            if decl["type"] != "LOOKUP" || decl["enabled"] == false {
                continue;
            }
            let field = codel_lang::lookup_field(id, &decl["lookup"]);
            if skip(text(&decl["from"])) {
                continue;
            }
            if let Some(source) = self.describe(text(&decl["from"])) {
                let output = source.get("value").unwrap_or(&source["fields"][field]);
                if let Some(ty) = output["type"].as_str() {
                    p.feature_inputs.insert(id.clone(), ty.into());
                }
            }
        }
        // A graph count is only valid for this traversal. Hops are added by
        // the calling step. Keep the logical relation and target on the call.
        for d in p
            .resources
            .get_mut("graph")
            .into_iter()
            .flat_map(|defs| defs.values_mut())
        {
            if !skip(text(&d["from"])) {
                self.bind_declaration("graph", d);
            }
        }
        // Raw live calls retain their source identity for positional replay.
        // Runtime::attach_evidence projects the journal before hashing it.
        p.runtime_declarations.clear();
        if let Some(config) = live {
            // Keep the projected identity for offline comparison without
            // changing the wire calls sent to live providers.
            for kind in ["list", "model", "state"] {
                for (id, raw) in p.resources.get(kind).into_iter().flatten() {
                    let Some(contract) = config.contracts.get(text(&raw["from"])) else {
                        continue;
                    };
                    let mut projected = raw.clone();
                    Self::project_declaration(kind, &mut projected, contract);
                    if projected != *raw {
                        p.runtime_declarations
                            .entry(kind.to_owned())
                            .or_default()
                            .insert(id.clone(), projected);
                    }
                }
            }
            return Ok(p);
        }
        for kind in ["list", "model", "state", "action"] {
            for d in p
                .resources
                .get_mut(kind)
                .into_iter()
                .flat_map(|group| group.values_mut())
            {
                self.bind_declaration(kind, d);
            }
        }
        Ok(p)
    }

    pub fn check(&self, p: &Program, required: &BTreeMap<(String, String), bool>) -> Result<()> {
        self.checked_feature_types(p, required).map(drop)
    }

    /// Validate an offline policy and return its catalog-specific Feature types.
    pub fn checked_feature_types(
        &self,
        p: &Program,
        required: &BTreeMap<(String, String), bool>,
    ) -> Result<BTreeMap<String, String>> {
        self.execution_types(p, required)
            .map(|(features, _)| features)
    }

    pub fn execution_types(
        &self,
        p: &Program,
        required: &BTreeMap<(String, String), bool>,
    ) -> Result<(codel_lang::FieldTypes, codel_lang::ExecutionTypes)> {
        self.validate_for(p, required, None)
    }
    // Live activation has separate custom routes and an opt-in delivery phase.
    pub(crate) fn validate_for(
        &self,
        p: &Program,
        required: &BTreeMap<(String, String), bool>,
        live: Option<&ResourceConfig>,
    ) -> Result<(codel_lang::FieldTypes, codel_lang::ExecutionTypes)> {
        let mut string_lookups = std::collections::BTreeSet::new();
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
            if op == "lookup" && keyed_lookup(info) {
                string_lookups.insert(id.clone());
            }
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
        let (features, variables) = types.checked_types(p)?;
        Ok((
            features,
            codel_lang::ExecutionTypes {
                variables,
                string_lookups,
                params: types.params,
                responses: types.responses,
                lists: types.lists,
                states: types.states,
            },
        ))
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
impl ResourceConfig {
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
            .filter(|contract| contract["type"] == "action" && self.deliveries.contains_key(to))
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
        if let Expression::FieldAccess(parts) = &p.expressions[s] {
            return fact(p, &parts.join("."));
        }
    }
    scalar_type(value)
}
fn keyed_lookup(c: &V) -> bool {
    c.get("value").is_some() || c.get("format").is_some()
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
            let keyed = keyed_lookup(c);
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
            let query = &d["lookup"];
            let result = match c.get("value") {
                Some(_) if query.get("field").is_some() => {
                    return Err(bad("scalar lookup takes no field"))
                }
                Some(value) => value,
                None => {
                    let name = codel_lang::lookup_field(id, query);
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
            // Lowering an equality into the access dimension must not
            // narrow the comparison rules for numeric operands.
            let compare = |name: &str, value: &str, ty: &str| {
                if value == "NUMBER" && ty == "INTEGER" {
                    Ok(())
                } else {
                    assign(name, value, ty)
                }
            };
            compare(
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
            if !temporal && c["requires_available_at"] == true && d["available_at_field"].is_null()
            {
                return Err(bad("missing publication timestamp"));
            }
            if let Some(field) = d["available_at_field"].as_str() {
                if c["available_at"]
                    .as_str()
                    .is_some_and(|mapped| mapped != field)
                {
                    return Err(bad("publication timestamp differs from Catalog"));
                }
                if !temporal
                    && c.get("requires_available_at").is_some()
                    && column(field)? != "INTEGER"
                {
                    return Err(bad("publication timestamp must be INTEGER seconds"));
                }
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
                    if v == "null" {
                        Ok(())
                    } else {
                        compare(&format!("{label}.{field}"), v, ty)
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
impl ResourceConfig {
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
}
