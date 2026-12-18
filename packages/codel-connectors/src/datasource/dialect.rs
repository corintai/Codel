//! Physical SQL syntax. Identifiers have passed the binding allowlist.
use super::sql::Type;
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Dialect {
    Sqlite,
    Postgres,
    RisingWave,
    MySql,
    ClickHouse,
}

impl Dialect {
    pub fn new(driver: &str) -> Result<Self> {
        Ok(match driver {
            "sqlite" => Self::Sqlite,
            "postgres" => Self::Postgres,
            "risingwave" => Self::RisingWave,
            "mysql" => Self::MySql,
            "clickhouse" => Self::ClickHouse,
            _ => return Err(invalid()),
        })
    }

    pub fn quote(self, name: &str) -> String {
        match self {
            Self::Postgres | Self::RisingWave => format!(r#""{name}""#),
            _ => format!("`{name}`"),
        }
    }

    pub fn table(self, cfg: &Config, table: &str) -> Result<String> {
        let (schema, name) = match table.split_once('.') {
            Some((schema, name)) => (Some(schema), name),
            None => (cfg.default_schema.as_deref(), table),
        };
        identifier(name)?;
        match schema {
            Some(schema) => {
                identifier(schema)?;
                Ok(format!("{}.{}", self.quote(schema), self.quote(name)))
            }
            None if self == Self::MySql => Ok(self.quote(name)),
            None => Err(invalid()),
        }
    }

    pub fn parameter(self, index: usize, ty: Type) -> String {
        match self {
            Self::Postgres | Self::RisingWave => format!("${index}"),
            Self::ClickHouse => format!("{{p{index}:{}}}", ty.clickhouse()),
            Self::MySql | Self::Sqlite => "?".into(),
        }
    }

    // Codel equality is case-sensitive, including on hosts whose default
    // collation ignores case or trailing spaces.
    pub fn column(self, name: &str, ty: Type) -> String {
        let col = self.quote(name);
        match (self, ty) {
            (Self::Sqlite, Type::Text) => format!("{col} COLLATE BINARY"),
            (Self::MySql, Type::Text) => format!("CAST({col} AS BINARY)"),
            (Self::Postgres, Type::Text) => format!(r#"{col} COLLATE "C""#),
            _ => col,
        }
    }

    pub fn aggregate(self, method: &str, field: &str, ty: Type) -> Result<String> {
        let col = self.column(field, ty);
        Ok(match method {
            "DISTINCT" if self == Self::ClickHouse => format!("uniqExact({col})"),
            "DISTINCT" => format!("COUNT(DISTINCT {col})"),
            "MIN" | "MAX" if ty.numeric() => {
                if self == Self::ClickHouse {
                    format!("{}OrNull({col})", method.to_ascii_lowercase())
                } else {
                    format!("{method}({col})")
                }
            }
            // Integer sums are exact. Transport the intermediate as text so
            // an average may have a numerator outside the Codel integer range.
            "SUM" | "AVG" if ty == Type::Integer => {
                let sum = match self {
                    Self::ClickHouse => format!("toString(sumOrNull(toDecimal128({col}, 0)))"),
                    Self::MySql => format!("CAST(SUM({col}) AS CHAR)"),
                    Self::RisingWave => format!("CAST(SUM({col}) AS VARCHAR)"),
                    _ => format!("CAST(SUM({col}) AS TEXT)"),
                };
                if method == "AVG" {
                    format!("{sum}, COUNT({col})")
                } else {
                    sum
                }
            }
            _ => return Err(err("E_BINDING", "unsupported SQL aggregate or column type")),
        })
    }
}
