//! Validate the closed, public language of contracts before copying any
//! operator-supplied metadata. Physical provider settings never enter it.
use super::*;
use codel_lang::pairs;

pub(super) fn schema(id: &str, c: &V) -> Result<()> {
    static SCHEMA: OnceLock<jsonschema::Validator> = OnceLock::new();
    let validator = SCHEMA.get_or_init(|| {
        jsonschema::draft7::new(
            &serde_json::from_str(include_str!("../../../schema/contract.json"))
                .expect("contract schema"),
        )
        .expect("valid contract schema")
    });
    if !validator.is_valid(c)
        || (c["type"] == "list" && c["key"]["type"] != "STRING" && c["match_type"] != "EXACT")
    {
        return Err(err("E_BINDING", format!("invalid contract for {id}")));
    }
    Ok(())
}

const MODES: [(&str, Capability); 3] = [
    ("lookup", Lookup),
    ("aggregate", Aggregate),
    ("temporal", Temporal),
];

pub(super) fn project_feature(
    c: &mut V,
    output: &routing::FeatureOutput,
    permitted: impl Fn(Capability) -> bool,
) -> bool {
    let allowed = |x: &V| output.fields.contains_key(text(x));
    let mut any = false;
    for (mode, cap) in MODES {
        let query = &c[mode];
        if query.is_null()
            || !permitted(cap)
            || (cap != Lookup
                && (!allowed(&c["timestamp"])
                    || c.get("available_at").is_some_and(|v| !allowed(v))))
            || (!output.uses_string_keys() && !items(&query["keys"]).iter().all(allowed))
            || query
                .get("dimensions")
                .is_some_and(|xs| !items(xs).iter().any(allowed))
        {
            c.as_object_mut().unwrap().remove(mode);
            continue;
        }
        if let Some(xs) = c[mode].get_mut("dimensions").and_then(V::as_array_mut) {
            xs.retain(allowed);
        }
        any = true;
    }
    if c.get("aggregate").is_none() && c.get("temporal").is_none() {
        c.as_object_mut().unwrap().remove("timestamp");
        c.as_object_mut().unwrap().remove("available_at");
    }
    if c.get("aggregate").is_none() {
        c.as_object_mut().unwrap().remove("requires_available_at");
    }
    any
}

// Validate the exported shape independently of the resource configuration. Resolve the shared
// field definitions in memory so a standalone catalog check needs no network.
pub(super) fn validate_catalog(data: &V) -> Result<()> {
    static SCHEMA: OnceLock<jsonschema::Validator> = OnceLock::new();
    let validator = SCHEMA.get_or_init(|| {
        let shared: V =
            serde_json::from_str(include_str!("../../../schema/contract.json")).unwrap();
        let schema: V = serde_json::from_str(include_str!("../../../schema/catalog.json")).unwrap();
        let registry = jsonschema::Registry::new()
            .add("https://codel.invalid/contract.json", shared)
            .unwrap()
            .prepare()
            .unwrap();
        jsonschema::draft7::options()
            .with_registry(&registry)
            .with_base_uri("https://codel.invalid/catalog.json")
            .build(&schema)
            .expect("catalog schema")
    });
    if !validator.is_valid(data) {
        return Err(invalid_catalog());
    }
    let mut names = BTreeSet::new();
    for (group, kind) in GROUPS {
        for (id, entry) in pairs(&data[group]) {
            if !names.insert(id) {
                return Err(invalid_catalog());
            }
            if kind == "list" && entry["key"]["type"] != "STRING" && entry["match_type"] != "EXACT"
            {
                return Err(invalid_catalog());
            }
            if kind != "feature" || entry.get("format").is_some() || entry.get("value").is_some() {
                continue;
            }
            for field in entry
                .get("timestamp")
                .into_iter()
                .chain(entry.get("available_at"))
            {
                let ty = &entry["fields"][text(field)]["type"];
                if !matches!(text(ty), "INTEGER" | "STRING") {
                    return Err(invalid_catalog());
                }
            }
            for (mode, _) in MODES {
                let query = &entry[mode];
                for field in items(&query["keys"])
                    .iter()
                    .chain(items(&query["dimensions"]))
                {
                    if entry["fields"].get(text(field)).is_none() {
                        return Err(invalid_catalog());
                    }
                }
            }
        }
    }
    Ok(())
}

impl ResourceConfig {
    pub(crate) fn validate_contracts(&self) -> Result<()> {
        for id in self
            .resources
            .keys()
            .map(|k| k.split_once('.').expect("validated route").1)
            .chain(self.deliveries.keys().map(String::as_str))
        {
            if !self.contracts.contains_key(id) {
                return Err(err("E_BINDING", format!("missing contract for {id}")));
            }
        }
        let mut datasets = Map::new();
        for (id, c) in &self.contracts {
            schema(id, c)?;
            let bad = || {
                err(
                    "E_BINDING",
                    format!("contract does not match binding for {id}"),
                )
            };
            let kind = text(&c["type"]);
            if kind == "action" {
                let targets = self.deliveries.get(id).ok_or_else(bad)?;
                for target in targets {
                    for field in self.actions[target].fields.iter().flatten() {
                        if c["params"]
                            .get(field)
                            .is_none_or(|f| f["required"] == false)
                        {
                            return Err(bad());
                        }
                    }
                }
                continue;
            }
            let r = self.resource(kind, id).ok_or_else(bad)?;
            let entry = &self.registry.0[&r.provider];
            match kind {
                "feature" => {
                    let source = self.sources.get(&r.provider).ok_or_else(bad)?;
                    let redis = source.driver == "redis";
                    let declared = datasets
                        .entry(r.provider.clone())
                        .or_insert_with(|| source.declared_dataset_types());
                    if !redis && declared.get(id).is_none_or(Map::is_empty) {
                        return Err(bad());
                    }
                    for field in c.get("timestamp").into_iter().chain(c.get("available_at")) {
                        let ty = declared
                            .get(id)
                            .and_then(|fields| fields.get(text(field)))
                            .ok_or_else(bad)?;
                        if !matches!(ty.as_str(), "INTEGER" | "STRING") {
                            return Err(bad());
                        }
                    }
                    for (mode, cap) in MODES {
                        let Some(query) = c.get(mode) else { continue };
                        if !entry.routes.contains_key(&cap) || (redis && cap != Lookup) {
                            return Err(bad());
                        }
                        if redis {
                            continue;
                        }
                        for field in items(&query["keys"])
                            .iter()
                            .chain(items(&query["dimensions"]))
                        {
                            if !declared[id].contains_key(text(field)) {
                                return Err(bad());
                            }
                        }
                    }
                }
                "service" => {
                    if r.operations.len() != pairs(&c["operations"]).count() {
                        return Err(bad());
                    }
                    for (name, op) in &r.operations {
                        let decl = c["operations"].get(name).ok_or_else(bad)?;
                        let params = &decl["params"];
                        let required = op.required_params();
                        if required
                            .iter()
                            .any(|k| params.get(k).is_none_or(|f| f["required"] == false))
                            || op.query_params.iter().any(|k| params.get(k).is_none())
                            || pairs(params)
                                .any(|(k, _)| !required.contains(k) && !op.query_params.contains(k))
                            || !op.mapping.is_empty()
                                && !op.mapping.keys().eq(pairs(&decl["response"])
                                    .map(|(k, _)| k)
                                    .collect::<BTreeSet<_>>())
                        {
                            return Err(bad());
                        }
                        let mut sample = json!({});
                        for (key, f) in pairs(params) {
                            sample[key] = match text(&f["type"]) {
                                "ARRAY" => json!([]),
                                "OBJECT" => json!({}),
                                _ => json!(1),
                            };
                        }
                        op.args(name, &sample).map_err(|_| bad())?;
                    }
                }
                "list" => {
                    let ty = text(&c["key"]["type"]);
                    if let Some(list) = self.lists.get(&r.provider) {
                        if !list.accepts_type(ty) {
                            return Err(bad());
                        }
                        list.validate_mode(text(&c["match_type"]))
                            .map_err(|_| bad())?;
                    }
                }
                "graph" => {
                    if let Some(g) = self.graphs.get(&r.provider) {
                        if c["relation"] != g.relation || c["target"] != g.target {
                            return Err(bad());
                        }
                    }
                }
                "model" => {
                    if let Some(m) = &entry.model {
                        let names =
                            |v: &V| pairs(v).map(|(k, _)| k.clone()).collect::<BTreeSet<_>>();
                        if names(&c["inputs"]) != m.inputs
                            || names(&c["outputs"]) != m.outputs
                            || m.input_types.iter().any(|(k, ty)| {
                                let actual = text(&c["inputs"][k]["type"]);
                                actual != ty && !(actual == "INTEGER" && ty == "NUMBER")
                            })
                            || pairs(&c["outputs"]).any(|(_, f)| f["type"] != "NUMBER")
                        {
                            return Err(bad());
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouped_catalog_is_closed_and_unambiguous_before_digest_check() {
        let valid = json!({
            "schema_version": VERSION, "revision": "0".repeat(64),
            "feature_sources": {"scores": {"fields":{"uid":{"type":"STRING"}},"lookup":{"keys":["uid"]}}},
            "state_stores": {"counts": {"description":"Counts","key_types":["STRING"],"value_types":["INTEGER"],"capabilities":["read"]}},
            "services": {"check": {"description":"Checks","operations":{"verify":{
                "description":"Verify","read_only":true,"params":{},"response":{"ok":{"type":"BOOLEAN","description":"OK"}}
            }}}}
        });
        validate_catalog(&valid).unwrap();
        let mut bad = valid.clone();
        bad["catalog"] = json!([]);
        assert!(validate_catalog(&bad).is_err());
        for (key, value) in [
            ("id", json!("scores")),
            ("type", json!("feature")),
            ("contract", json!({})),
            ("capabilities", json!(["feature.lookup"])),
        ] {
            let mut bad = valid.clone();
            bad["feature_sources"]["scores"][key] = value;
            assert!(validate_catalog(&bad).is_err(), "{key}");
        }
        let mut bad = valid.clone();
        bad["state_stores"]["scores"] = valid["state_stores"]["counts"].clone();
        assert!(validate_catalog(&bad).is_err());
        bad = valid.clone();
        bad["feature_sources"]["scores"]["lookup"]["keys"] = json!(["missing"]);
        assert!(validate_catalog(&bad).is_err());
        bad = valid.clone();
        bad["state_stores"]["counts"]
            .as_object_mut()
            .unwrap()
            .remove("capabilities");
        assert!(validate_catalog(&bad).is_err());
        bad["state_stores"]["counts"]["capabilities"] = json!(["write"]);
        assert!(validate_catalog(&bad).is_err());
        bad = valid;
        bad["services"]["check"]["operations"]["verify"]
            .as_object_mut()
            .unwrap()
            .remove("read_only");
        assert!(validate_catalog(&bad).is_err());
    }
}
