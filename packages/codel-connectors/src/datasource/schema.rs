//! Explicit metadata checks. Never fetch an application row or print driver errors.
use super::*;
use codel_lang::items;
use dialect::Dialect;
use sql::Type;
#[cfg(any(feature = "pg-wire", feature = "mysql"))]
use sqlx::{Executor, Statement};

type Columns = BTreeMap<String, String>;

impl Config {
    pub fn has_sql_entities(&self) -> bool {
        self.driver != "redis" && !self.entities.is_empty()
    }

    pub fn schema_timeout(&self) -> Duration {
        Duration::from_millis(self.timeout_ms.clamp(1, 120000))
    }

    /// Return fields whose types are only available at execution time.
    pub async fn check_schema(&self, contracts: &BTreeMap<String, V>) -> Result<Vec<String>> {
        require(&self.driver)?;
        let source = Source::open(self.clone())?;
        let cfg = &source.config;
        let dialect = Dialect::new(&cfg.driver)?;
        let mut unverified = Vec::new();
        for (alias, entity) in &cfg.entities {
            let table = entity.table.as_deref().unwrap_or(alias);
            let contract = contracts.get(alias).ok_or_else(invalid)?;
            let mut expected = entity.physical_columns(contract, alias, &mut unverified)?;
            for (key, value) in &cfg.scope {
                expected.push((key, Expected::Scalar(Type::of(value)?)));
            }
            let quoted = dialect.table(cfg, table).map_err(|_| {
                err(
                    "E_BINDING",
                    format!("invalid SQL table or schema for {alias}"),
                )
            })?;
            let mut mapping = Mapping {
                table: Some(table.to_owned()),
                ..Mapping::default()
            };
            for (key, _) in &expected {
                identifier(key)?;
                if !cfg.scope.contains_key(*key) {
                    mapping.keys.push(key.to_string());
                }
            }
            if let Some(access) = &cfg.access {
                access.check(cfg, &mapping)?;
            }
            let columns = source
                .describe_table(&quoted)
                .await
                .map_err(|e| err(&e.code, format!("{alias} ({table}): {}", e.message)))?;
            for (name, ty) in expected {
                let actual = columns.get(name).ok_or_else(|| {
                    err(
                        "E_BINDING",
                        format!("{alias} ({table}): missing column {name}"),
                    )
                })?;
                if dialect == Dialect::Sqlite && actual.is_empty() {
                    unverified.push(format!("{alias}.{name}"));
                } else if !ty.accepts(dialect, actual) {
                    return Err(err("E_BINDING", format!(
                        "{alias} ({table}): column {name} expects {}, database reports {actual}", ty.label()
                    )));
                }
            }
        }
        unverified.sort();
        unverified.dedup();
        Ok(unverified)
    }
}

impl Source {
    async fn describe_table(&self, table: &str) -> Result<Columns> {
        // The same checked and quoted identifiers are used in execution.
        let missing = || err("E_BINDING", "table or view missing or inaccessible");
        let failed = || err("E_PROVIDER", "cannot read SQL metadata");
        #[cfg(any(feature = "pg-wire", feature = "mysql"))]
        let select = format!("SELECT * FROM {table} LIMIT 0");
        #[cfg(any(feature = "pg-wire", feature = "mysql"))]
        macro_rules! describe {
            ($pool:expr) => {{
                let statement = $pool.prepare(select.as_str()).await.map_err(|e| {
                    if matches!(e, sqlx::Error::Database(_)) {
                        missing()
                    } else {
                        failed()
                    }
                })?;
                statement
                    .columns()
                    .iter()
                    .map(|c| (c.name().to_owned(), c.type_info().name().to_owned()))
                    .collect()
            }};
        }
        let columns: Columns = match self.database().await? {
            #[cfg(feature = "pg-wire")]
            Database::Pg(pool) => describe!(pool),
            #[cfg(feature = "mysql")]
            Database::MySql(pool) => describe!(pool),
            Database::Sqlite(pool) => {
                // SQLite statement metadata can lose declared types and report
                // NULL for expressions. Use the schema, even for empty tables.
                let (schema, name) = table.split_once('.').ok_or_else(invalid)?;
                let sql = format!("PRAGMA {schema}.table_xinfo({name})");
                let rows = sqlx::query(&sql)
                    .fetch_all(pool)
                    .await
                    .map_err(|_| failed())?;
                rows.into_iter()
                    .map(|row| {
                        Ok((
                            row.try_get("name").map_err(|_| failed())?,
                            row.try_get("type").map_err(|_| failed())?,
                        ))
                    })
                    .collect::<Result<_>>()?
            }
            #[cfg(feature = "clickhouse")]
            Database::ClickHouse(..) => {
                let rows = self
                    .query(&format!("DESCRIBE TABLE {table}"), vec![])
                    .await
                    .map_err(|_| err("E_PROVIDER", "cannot describe table or view"))?;
                rows.into_iter()
                    .map(|row| match row.as_slice() {
                        [V::String(name), V::String(ty), ..] => Ok((name.clone(), ty.clone())),
                        _ => Err(failed()),
                    })
                    .collect::<Result<_>>()?
            }
            #[cfg(feature = "redis")]
            _ => return Err(invalid()),
        };
        if columns.is_empty() {
            return Err(missing());
        }
        Ok(columns)
    }
}

#[derive(Clone, Copy)]
enum Expected {
    Scalar(Type),
    Json,
    Flag,
}

impl Entity {
    fn physical_columns<'a>(
        &'a self,
        contract: &V,
        alias: &str,
        unverified: &mut Vec<String>,
    ) -> Result<Vec<(&'a str, Expected)>> {
        let mut fields = Vec::new();
        let list = contract["type"] == "list";
        // Temporal queries read a snapshot even when the default field
        // "records" is implicit. Aggregates can also use a snapshot.
        let snapshot = !list && (self.field.is_some() || contract.get("temporal").is_some());
        let rows = list
            || contract.get("lookup").is_some()
            || (contract.get("aggregate").is_some() && self.field.is_none());
        if list {
            let ty = if self.expires_at.is_some() {
                Expected::Scalar(match contract["key"]["type"].as_str() {
                    Some("INTEGER") => Type::Integer,
                    Some("NUMBER") => Type::Number,
                    Some("STRING") => Type::Text,
                    Some("BOOLEAN") => Type::Boolean,
                    _ => return Err(invalid()),
                })
            } else {
                Expected::Json
            };
            fields.push((self.field.as_deref().unwrap_or("members"), ty));
        } else if snapshot {
            fields.push((self.field.as_deref().unwrap_or("records"), Expected::Json));
        }
        for (name, ty) in &self.columns {
            if rows
                || ["aggregate", "temporal"].iter().any(|mode| {
                    items(&contract[mode]["dimensions"])
                        .iter()
                        .any(|dim| dim == name)
                })
            {
                fields.push((name.as_str(), Expected::Scalar(*ty)));
            } else {
                unverified.push(format!("{alias}.{name}"));
            }
        }
        for col in [
            &self.expires_at,
            &self.visible_at,
            &self.watermark,
            &self.available_at,
        ]
        .into_iter()
        .flatten()
        {
            fields.push((col, Expected::Scalar(Type::Integer)));
        }
        if let Some(name) = &self.source_revision {
            fields.push((name, Expected::Scalar(Type::Text)));
        }
        if let Some(name) = &self.found {
            fields.push((name, Expected::Flag));
        }
        Ok(fields)
    }
}

impl Expected {
    fn label(self) -> &'static str {
        match self {
            Self::Scalar(Type::Text) => "STRING",
            Self::Scalar(Type::Integer) => "INTEGER",
            Self::Scalar(Type::Number) => "NUMBER",
            Self::Scalar(Type::Boolean) => "BOOLEAN",
            Self::Flag => "boolean or integer",
            Self::Json => "JSON or text",
        }
    }

    fn accepts(self, dialect: Dialect, actual: &str) -> bool {
        use Type::*;
        let upper = actual.trim().to_ascii_uppercase();
        let mut ty = upper.as_str();
        if dialect == Dialect::ClickHouse {
            let Ok(inner) = clickhouse_type(ty) else {
                return false;
            };
            ty = inner;
        }
        let base = ty.split(['(', ' ']).next().unwrap_or_default();
        let kind = match dialect {
            Dialect::Sqlite => match base {
                "BOOL" | "BOOLEAN" => Boolean,
                _ if ty.contains("INT") => Integer,
                _ if ["CHAR", "CLOB", "TEXT"].iter().any(|s| ty.contains(s)) => Text,
                "REAL" | "DOUBLE" | "FLOAT" | "NUMERIC" | "DECIMAL" => Number,
                _ => return false,
            },
            Dialect::Postgres | Dialect::RisingWave => match ty {
                "INT2" | "INT4" | "INT8" => Integer,
                "FLOAT4" | "FLOAT8" | "NUMERIC" => Number,
                "VARCHAR" | "TEXT" | "BPCHAR" => Text,
                "BOOL" => Boolean,
                "JSON" | "JSONB" => return matches!(self, Self::Json),
                _ => return false,
            },
            Dialect::MySql => match base {
                "TINYINT" | "SMALLINT" | "MEDIUMINT" | "INT" | "BIGINT" => Integer,
                "FLOAT" | "DOUBLE" | "DECIMAL" => Number,
                "VARCHAR" | "TEXT" | "CHAR" | "LONGTEXT" | "MEDIUMTEXT" | "TINYTEXT" => Text,
                "BOOLEAN" => Boolean,
                "JSON" => return matches!(self, Self::Json),
                _ => return false,
            },
            Dialect::ClickHouse => match base {
                "INT8" | "INT16" | "INT32" | "INT64" | "UINT8" | "UINT16" | "UINT32" | "UINT64" => {
                    Integer
                }
                "FLOAT32" | "FLOAT64" | "DECIMAL" => Number,
                "STRING" | "FIXEDSTRING" => Text,
                "BOOL" => Boolean,
                _ => return false,
            },
        };
        match self {
            Self::Scalar(Number) => kind.numeric(),
            Self::Scalar(Boolean) if dialect == Dialect::Sqlite => {
                matches!(kind, Integer | Boolean)
            }
            Self::Scalar(expected) => kind == expected,
            Self::Flag => matches!(kind, Integer | Boolean),
            Self::Json => kind == Text,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Dialect::*;
    use Expected::Scalar;
    use Type::*;

    #[test]
    fn type_compatibility_respects_driver_types_and_numeric_widening() {
        for (dialect, text, int, number, flag) in [
            (
                Sqlite,
                "VARCHAR(64)",
                "BIGINT",
                "DOUBLE PRECISION",
                "INTEGER",
            ),
            (Postgres, "BPCHAR", "INT4", "NUMERIC", "BOOL"),
            (RisingWave, "VARCHAR", "INT8", "FLOAT8", "BOOL"),
            (MySql, "LONGTEXT", "BIGINT UNSIGNED", "DECIMAL", "BOOLEAN"),
            (
                ClickHouse,
                "LowCardinality(Nullable(String))",
                "Nullable(UInt32)",
                "Decimal(12, 3)",
                "Bool",
            ),
        ] {
            assert!(Scalar(Text).accepts(dialect, text));
            assert!(Scalar(Boolean).accepts(dialect, flag));
            assert!(Scalar(Integer).accepts(dialect, int));
            assert!(Scalar(Number).accepts(dialect, int));
            assert!(Scalar(Number).accepts(dialect, number));
            assert!(!Scalar(Integer).accepts(dialect, number));
            assert!(!Scalar(Number).accepts(dialect, text));
            assert!(!Scalar(Text).accepts(dialect, int));
            assert!(!Scalar(Text).accepts(dialect, "BLOB"));
        }
        assert!(Expected::Json.accepts(Postgres, "JSONB"));
        assert!(!Scalar(Text).accepts(Postgres, "JSONB"));
        assert!(!Scalar(Boolean).accepts(Postgres, "INT8"));
    }
}
