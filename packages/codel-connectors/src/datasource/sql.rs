//! Lower logical queries to immutable SQL and ordered parameter slots.
use super::{dialect::Dialect, *};
use codel_lang::{Expression, FeatureQuery, Operator};

#[derive(Clone, Copy, Debug, Default, Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Type {
    #[default]
    Text,
    Integer,
    Number,
    Boolean,
}

impl Type {
    pub fn numeric(self) -> bool {
        matches!(self, Self::Integer | Self::Number)
    }
    pub fn clickhouse(self) -> &'static str {
        match self {
            Self::Text => "String",
            Self::Integer => "Int64",
            Self::Number => "Float64",
            Self::Boolean => "Bool",
        }
    }
    fn of(value: &V) -> Result<Self> {
        match value {
            V::String(_) => Ok(Self::Text),
            V::Bool(_) => Ok(Self::Boolean),
            V::Number(n) if n.is_i64() => Ok(Self::Integer),
            V::Number(_) => Ok(Self::Number),
            _ => Err(invalid()),
        }
    }
    fn accepts(self, value: &V) -> bool {
        match self {
            Self::Text => value.is_string(),
            Self::Boolean => value.is_boolean(),
            Self::Integer => codel_lang::matches_type(value, "INTEGER"),
            Self::Number => codel_lang::matches_type(value, "NUMBER"),
        }
    }
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Events {
    pub timestamp: String,
    pub available_at: Option<String>,
    #[serde(default)]
    pub append_only: bool,
    #[serde(default)]
    pub dimension_type: Type,
    #[serde(default)]
    pub columns: BTreeMap<String, Type>,
}

impl Events {
    pub(super) fn from_query(q: &FeatureQuery, declaration: &V, entity: &Entity) -> Result<Self> {
        let mut columns = BTreeMap::new();
        let column_type = |name: &str, inferred: Type| -> Result<Type> {
            let ty = if entity.columns.is_empty() {
                inferred
            } else {
                *entity
                    .columns
                    .get(name)
                    .ok_or_else(|| err("E_BINDING", format!("undeclared event column {name}")))?
            };
            Ok(ty)
        };
        for filter in &q.predicates {
            let [field] = filter.path.as_slice() else {
                return Err(invalid());
            };
            let ty = match &filter.operand {
                Expression::Literal(v) if !v.is_null() => Type::of(v)?,
                Expression::Unary(codel_lang::UnaryOperator::Negate, _) => Type::Number,
                _ if !matches!(filter.op, Operator::Eq | Operator::Ne) => Type::Number,
                _ => Type::Text,
            };
            columns.insert(field.clone(), column_type(field, ty)?);
        }
        if q.method != "COUNT" {
            let field = q.field.as_deref().ok_or_else(invalid)?;
            let inferred = if q.method == "DISTINCT" {
                columns.get(field).copied().unwrap_or(Type::Text)
            } else {
                Type::Integer
            };
            columns.insert(field.to_owned(), column_type(field, inferred)?);
        }
        let declared = declaration["available_at_field"].as_str();
        if let (Some(a), Some(b)) = (declared, entity.available_at.as_deref()) {
            if a != b {
                return Err(invalid());
            }
        }
        Ok(Self {
            timestamp: q.timestamp.clone(),
            available_at: declared
                .map(str::to_owned)
                .or_else(|| entity.available_at.clone()),
            append_only: entity.append_only,
            dimension_type: entity
                .columns
                .get(&q.dimension)
                .copied()
                .unwrap_or_default(),
            columns,
        })
    }
}

enum Slot {
    Key(String, Option<Type>),
    Dimension(Type),
    Constant(V),
    Cutoff,
    Start(i64),
    Predicate(usize, Type),
}

struct Builder {
    dialect: Dialect,
    table: String,
    predicates: Vec<String>,
    slots: Vec<Slot>,
}

impl Builder {
    fn new(cfg: &Config, m: &Mapping) -> Result<Self> {
        let dialect = Dialect::new(&cfg.driver)?;
        let table = m.table.as_deref().ok_or_else(invalid)?;
        let (schema, table) = match table.split_once('.') {
            Some((schema, table)) => (Some(schema), table),
            None => (cfg.default_schema.as_deref(), table),
        };
        let table = match schema {
            Some(schema) => format!("{}.{}", dialect.quote(schema), dialect.quote(table)),
            None if dialect == Dialect::MySql => dialect.quote(table),
            None => return Err(invalid()),
        };
        let mut b = Self {
            dialect,
            table,
            predicates: vec![],
            slots: vec![],
        };
        for key in &m.keys {
            if let Some(e) = &m.events {
                b.filter(
                    key,
                    "=",
                    e.dimension_type,
                    Slot::Dimension(e.dimension_type),
                );
            } else {
                // ClickHouse needs a concrete wire type in the SQL template.
                let ty = m
                    .key_types
                    .get(key)
                    .copied()
                    .or_else(|| (dialect == Dialect::ClickHouse).then_some(Type::Text));
                b.filter(key, "=", ty.unwrap_or_default(), Slot::Key(key.clone(), ty));
            }
        }
        for (key, value) in &cfg.scope {
            b.filter(key, "=", Type::of(value)?, Slot::Constant(value.clone()));
        }
        Ok(b)
    }
    fn filter(&mut self, key: &str, op: &str, ty: Type, slot: Slot) {
        let col = if matches!(slot, Slot::Key(_, None)) {
            self.dialect.quote(key)
        } else {
            self.dialect.column(key, ty)
        };
        self.slots.push(slot);
        let param = self.dialect.parameter(self.slots.len(), ty);
        self.predicates.push(format!("{col} {op} {param}"));
    }
    fn finish(self, projection: String, tail: String, aggregate: Option<String>) -> Template {
        let mut sql = format!("SELECT {projection} FROM {}", self.table);
        if !self.predicates.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&self.predicates.join(" AND "));
        }
        sql.push_str(&tail);
        Template {
            sql,
            slots: self.slots,
            aggregate,
        }
    }
}

pub(super) struct Template {
    sql: String,
    slots: Vec<Slot>,
    pub aggregate: Option<String>,
}

impl Template {
    pub fn snapshot(cfg: &Config, id: &str, m: &Mapping, strict: bool) -> Result<Self> {
        let mut b = Builder::new(cfg, m)?;
        let d = b.dialect;
        let mut columns = vec![d.quote(m.field.as_deref().unwrap_or(id))];
        if let Some(expiry) = &m.expires_at {
            if let Some(at) = &m.visible_at {
                b.filter(at, "<=", Type::Integer, Slot::Cutoff);
            }
            let column = d.quote(expiry);
            b.slots.push(Slot::Cutoff);
            let cutoff = d.parameter(b.slots.len(), Type::Integer);
            b.predicates
                .push(format!("({column} IS NULL OR {column} > {cutoff})"));
            return Ok(b.finish(columns.remove(0), " LIMIT 10001".into(), None));
        }
        let mut tail = String::new();
        if let Some(at) = &m.visible_at {
            columns.push(d.quote(at));
            b.filter(at, "<=", Type::Integer, Slot::Cutoff);
            tail = format!(" ORDER BY {} DESC", d.quote(at));
        }
        if strict {
            columns.push(d.quote(m.watermark.as_deref().ok_or_else(invalid)?));
            columns.push(d.quote(m.source_revision.as_deref().ok_or_else(invalid)?));
        }
        if let Some(found) = &m.found {
            columns.push(d.quote(found));
        }
        tail.push_str(" LIMIT 2");
        Ok(b.finish(columns.join(", "), tail, None))
    }

    pub fn events(cfg: &Config, m: &Mapping, q: &FeatureQuery, declaration: &V) -> Result<Self> {
        let e = m.events.as_ref().ok_or_else(invalid)?;
        if q.timestamp != e.timestamp || m.keys[0] != q.dimension {
            return Err(invalid());
        }
        let mut b = Builder::new(cfg, m)?;
        let advanced = matches!(q.method.as_str(), "STDDEV" | "MEDIAN" | "PERCENTILE");
        let sqlite_window = advanced && b.dialect == Dialect::Sqlite;
        let pct = if q.method == "PERCENTILE" {
            declaration["percentile"].as_u64().unwrap_or(50)
        } else {
            50
        };
        if pct > 100 {
            return Err(invalid());
        }
        let mut projection = if q.method == "COUNT" {
            "COUNT(*)".into()
        } else {
            let field = q.field.as_deref().ok_or_else(invalid)?;
            let ty = *e.columns.get(field).ok_or_else(invalid)?;
            if advanced && ty.numeric() {
                let col = b.dialect.quote(field);
                match (b.dialect, q.method.as_str()) {
                    (Dialect::Sqlite, _) => format!("CAST({col} AS REAL) AS x"),
                    (Dialect::Postgres | Dialect::RisingWave, "STDDEV") => {
                        format!("CAST(STDDEV_POP({col}) AS DOUBLE PRECISION)")
                    }
                    (Dialect::Postgres | Dialect::RisingWave, _) => {
                        let fraction = pct as f64 / 100.0;
                        format!("PERCENTILE_CONT({fraction:.2}) WITHIN GROUP (ORDER BY CAST({col} AS DOUBLE PRECISION))")
                    }
                    _ => return Err(invalid()),
                }
            } else {
                b.dialect.aggregate(&q.method, field, ty)?
            }
        };
        // Push every condition or reject the binding. Partial aggregation
        // cannot be repaired after the database has discarded source rows.
        if let Some(seconds) = q.window_seconds {
            b.filter(&q.timestamp, ">=", Type::Integer, Slot::Start(seconds));
        }
        b.filter(&q.timestamp, "<", Type::Integer, Slot::Cutoff);
        if let Some(col) = &e.available_at {
            // Keep unknown publication times in the query so they cannot
            // silently turn incomplete history into a successful zero count.
            let column = b.dialect.quote(col);
            b.slots.push(Slot::Cutoff);
            let cutoff = b.dialect.parameter(b.slots.len(), Type::Integer);
            b.predicates
                .push(format!("({column} IS NULL OR {column} <= {cutoff})"));
            if sqlite_window {
                projection.push_str(&format!(", {column} AS published"));
            } else {
                projection.push_str(&format!(", COUNT(*) - COUNT({column})"));
            }
        }
        for (i, filter) in q.predicates.iter().enumerate() {
            // Repeated conjuncts use a single SQL slot. Keep the original
            // index to bind later fact operands from the observation.
            if q.predicates[..i].contains(filter) {
                continue;
            }
            let [field] = filter.path.as_slice() else {
                return Err(invalid());
            };
            let ty = *e.columns.get(field).ok_or_else(invalid)?;
            let op = match filter.op {
                Operator::Eq => "=",
                Operator::Ne => "<>",
                Operator::Lt if ty.numeric() => "<",
                Operator::Le if ty.numeric() => "<=",
                Operator::Gt if ty.numeric() => ">",
                Operator::Ge if ty.numeric() => ">=",
                _ => return Err(err("E_BINDING", "unsupported SQL predicate")),
            };
            let slot = match &filter.operand {
                Expression::Literal(V::Null)
                    if matches!(filter.op, Operator::Eq | Operator::Ne) =>
                {
                    let suffix = if filter.op == Operator::Eq {
                        "IS NULL"
                    } else {
                        "IS NOT NULL"
                    };
                    b.predicates
                        .push(format!("{} {suffix}", b.dialect.quote(field)));
                    continue;
                }
                Expression::Literal(v) if ty.accepts(v) => Slot::Constant(v.clone()),
                Expression::FieldAccess(_) => Slot::Predicate(i, ty),
                Expression::Unary(codel_lang::UnaryOperator::Negate, _) if ty.numeric() => {
                    Slot::Predicate(i, ty)
                }
                _ => return Err(invalid()),
            };
            b.filter(field, op, ty, slot);
        }
        let mut template = b.finish(projection, String::new(), Some(q.method.clone()));
        if sqlite_window {
            let base = &template.sql;
            let missing = if e.available_at.is_some() {
                ", (SELECT COUNT(*) FROM data WHERE published IS NULL)"
            } else {
                ""
            };
            template.sql = if q.method == "STDDEV" {
                format!(
                    "WITH data AS ({base}), centered AS (
                    SELECT x-AVG(x) OVER () AS dx FROM data
                ) SELECT AVG(dx*dx), COUNT(dx){missing} FROM centered"
                )
            } else {
                format!(
                    "WITH data AS ({base}), ranked AS (
                    SELECT x, ROW_NUMBER() OVER (ORDER BY x)-1 AS i,
                    (COUNT(*) OVER ()-1)*{pct} AS pos FROM data WHERE x IS NOT NULL
                ) SELECT MIN(x), MAX(x), MAX(pos)%100{missing} FROM ranked
                WHERE i BETWEEN pos/100 AND (pos+99)/100"
                )
            };
        }
        Ok(template)
    }

    pub fn bind(&self, c: &Call) -> Result<(&str, Vec<V>)> {
        let mut values = Vec::with_capacity(self.slots.len());
        for slot in &self.slots {
            let v = match slot {
                Slot::Key(key, ty) => {
                    let value = if c.kind == "feature" {
                        &c.args["dimension"]
                    } else {
                        &c.args["key"][key]
                    };
                    if ty.is_some_and(|t| !t.accepts(value)) || Type::of(value).is_err() {
                        return Err(invalid());
                    }
                    value.clone()
                }
                Slot::Dimension(ty) if ty.accepts(&c.args["dimension"]) => {
                    c.args["dimension"].clone()
                }
                Slot::Predicate(i, ty) if ty.accepts(&c.args["filters"][*i][2]) => {
                    c.args["filters"][*i][2].clone()
                }
                Slot::Constant(v) => v.clone(),
                Slot::Cutoff => json!(c.as_of),
                Slot::Start(seconds) => json!(c.as_of.saturating_sub(*seconds)),
                _ => return Err(invalid()),
            };
            values.push(v);
        }
        Ok((&self.sql, values))
    }
}

pub(super) fn result(method: &str, rows: Rows) -> Result<V> {
    let [row] = rows.as_slice() else {
        return Err(invalid());
    };
    let value = match (method, row.as_slice()) {
        ("STDDEV" | "MEDIAN" | "PERCENTILE", [V::Null])
        | ("STDDEV", [V::Null, _])
        | ("MEDIAN" | "PERCENTILE", [V::Null, V::Null, V::Null]) => V::Null,
        ("STDDEV" | "MEDIAN" | "PERCENTILE", [v]) => {
            codel_lang::number(v.as_f64().ok_or_else(invalid)?)?
        }
        ("STDDEV", [v, _]) => codel_lang::number(v.as_f64().ok_or_else(invalid)?.sqrt())?,
        ("MEDIAN" | "PERCENTILE", [a, b, p]) => {
            let lo = a.as_f64().ok_or_else(invalid)?;
            let hi = b.as_f64().ok_or_else(invalid)?;
            codel_lang::number(lo + (hi - lo) * (p.as_f64().ok_or_else(invalid)? / 100.0))?
        }
        ("COUNT" | "DISTINCT", [n]) => {
            codel_lang::integer(n.as_u64().ok_or_else(invalid)? as i128)?
        }
        ("MIN" | "MAX" | "SUM", [V::Null]) | ("AVG", [V::Null, _]) => V::Null,
        ("MIN" | "MAX", [n]) => codel_lang::number(n.as_f64().ok_or_else(invalid)?)?,
        ("SUM", [V::String(s)]) => codel_lang::integer(s.parse().map_err(|_| invalid())?)?,
        ("AVG", [V::String(s), n]) => codel_engine::integer_average(
            s.parse().map_err(|_| invalid())?,
            n.as_u64().ok_or_else(invalid)?,
        )?,
        _ => return Err(invalid()),
    };
    Ok(json!({"aggregate":method,"value":value}))
}
