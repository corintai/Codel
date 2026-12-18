//! Deployment allowlists apply to resolved physical names, including aliases.
use super::*;
use std::collections::BTreeSet;

#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SqlAccess {
    pub schemas: Option<BTreeSet<String>>,
    pub tables: Option<Tables>,
}

#[derive(Clone, Deserialize)]
#[serde(untagged)]
pub enum Tables {
    Names(BTreeSet<String>),
    Scoped(BTreeMap<String, Columns>),
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Columns {
    columns: BTreeSet<String>,
}

impl SqlAccess {
    pub(super) fn check(&self, config: &Config, mapping: &Mapping) -> Result<()> {
        let table = mapping.table.as_deref().ok_or_else(invalid)?;
        let (schema, name) = match table.split_once('.') {
            Some((schema, name)) => (Some(schema), name),
            None => (config.default_schema.as_deref(), table),
        };
        let denied = || err("E_BINDING", "physical SQL access denied by provider");
        if let Some(allowed) = &self.schemas {
            if !schema.is_some_and(|s| allowed.contains(s)) {
                return Err(denied());
            }
        }
        if let Some(tables) = &self.tables {
            // An unqualified grant applies only in the configured default schema.
            let qualified = schema.map(|s| format!("{s}.{name}"));
            let default = schema == config.default_schema.as_deref();
            match tables {
                Tables::Names(names) => {
                    if !(default && names.contains(name)
                        || qualified.is_some_and(|key| names.contains(&key)))
                    {
                        return Err(denied());
                    }
                }
                Tables::Scoped(grants) => {
                    let grant = qualified
                        .as_ref()
                        .and_then(|k| grants.get(k))
                        .or_else(|| if default { grants.get(name) } else { None })
                        .ok_or_else(denied)?;
                    if !mapping.columns().is_subset(&grant.columns) {
                        return Err(denied());
                    }
                }
            }
        }
        Ok(())
    }
}

impl Mapping {
    pub(super) fn columns(&self) -> BTreeSet<String> {
        let mut columns: BTreeSet<_> = self.keys.iter().cloned().collect();
        if let Some(events) = &self.events {
            columns.insert(events.timestamp.clone());
            columns.extend(events.available_at.iter().cloned());
            columns.extend(events.columns.keys().cloned());
        } else {
            columns.extend(
                [
                    &self.field,
                    &self.expires_at,
                    &self.visible_at,
                    &self.watermark,
                    &self.source_revision,
                    &self.found,
                ]
                .into_iter()
                .flatten()
                .cloned(),
            );
        }
        columns
    }
}
