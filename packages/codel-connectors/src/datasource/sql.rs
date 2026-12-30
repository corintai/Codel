//! Lower logical queries to immutable SQL and ordered parameter slots.
use super::{dialect::Dialect, *};
use codel_lang::{Expression, FeatureQuery, Operator};

#[derive(Clone, Copy, Debug, Default, Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "UPPERCASE")]
pub(super) enum Type {
    #[default]
    #[serde(rename = "STRING")]
    Text,
    Integer,
    Number,
    Boolean,
}

impl Type {
    // SQLite affinities do not enforce the logical scalar contract.
    // Null is handled independently by predicate and reduction semantics.
    fn sqlite_invalid(self, col: &str) -> String {
        let max = codel_lang::MAX_INT;
        let range = format!("{col} NOT BETWEEN -{max} AND {max}");
        let bad = match self {
            Self::Integer => format!("typeof({col}) <> 'integer' OR {range}"),
            Self::Number => format!(
                "typeof({col}) NOT IN ('integer','real') OR (typeof({col}) = 'integer' AND {range}) OR abs(CAST({col} AS REAL)) > 1.7976931348623157e308"
            ),
            Self::Boolean => format!("typeof({col}) <> 'integer' OR {col} NOT IN (0,1)"),
            Self::Text => format!("typeof({col}) <> 'text'"),
        };
        format!("({col} IS NOT NULL AND ({bad}))")
    }

    // Validate the stored value in its native type, independently of
    // comparison parameter promotion. SQL BIGINT is wider than INTEGER.
    fn invalid_predicate(self, dialect: Dialect, field: &str) -> Option<String> {
        let col = dialect.quote(field);
        if dialect == Dialect::Sqlite {
            return Some(self.sqlite_invalid(&col));
        }
        let max = codel_lang::MAX_INT;
        (self == Self::Integer).then(|| {
            format!(
            "({col} IS NOT NULL AND ({col} NOT BETWEEN -{max} AND {max} OR FLOOR({col}) <> {col}))"
        )
        })
    }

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
    pub(super) fn of(value: &V) -> Result<Self> {
        match value {
            V::String(_) => Ok(Self::Text),
            V::Bool(_) => Ok(Self::Boolean),
            V::Number(n) if n.is_i64() => Ok(Self::Integer),
            V::Number(_) => Ok(Self::Number),
            _ => Err(invalid()),
        }
    }
    // Comparison accepts either numeric width. Keep the column type for
    // storage validation and use the wider type only for the operand.
    fn comparison_type(self) -> Self {
        if self.numeric() {
            Self::Number
        } else {
            self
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

// SQL pushdown compares Unix seconds, never provider-specific string casts.
// An undeclared physical publication column is implicitly INTEGER.
pub(super) fn check_publication_type(entity: &Entity, field: &str) -> Result<()> {
    if entity
        .columns
        .get(field)
        .is_some_and(|ty| *ty != Type::Integer)
    {
        return Err(err(
            "E_BINDING",
            format!("SQL publication column {field} must be INTEGER seconds"),
        ));
    }
    Ok(())
}

// Highest priority wins across matching rows, regardless of scan order.
pub(super) fn check_flag(flag: u64) -> Result<()> {
    match flag {
        0 => Ok(()),
        4 => Err(err("E_TYPE", "invalid predicate input")),
        3 => Err(history()),
        2 => Err(err("E_PROVIDER", "invalid event timestamp")),
        1 => Err(err("E_PROVIDER", "invalid aggregate input")),
        _ => Err(invalid()),
    }
}

impl Events {
    pub(super) fn from_query(
        q: &FeatureQuery,
        declaration: &V,
        entity: &Entity,
        timestamp: &str,
    ) -> Result<Self> {
        let mut columns = BTreeMap::new();
        // An alternate access key moves the original equality into the
        // filter list. It must still participate in physical column grants.
        if let Some(ty) = entity.columns.get(&q.dimension) {
            columns.insert(q.dimension.clone(), *ty);
        }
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
        if let Some(field) = declared.or(entity.available_at.as_deref()) {
            check_publication_type(entity, field)?;
        }
        Ok(Self {
            timestamp: timestamp.to_owned(),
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
    Key(String, Option<Type>, Option<usize>),
    Dimension(Type),
    Constant(V),
    Cutoff,
    Start(i64),
    Boundary(&'static str),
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
        let table = dialect.table(cfg, table)?;
        let mut b = Self {
            dialect,
            table,
            predicates: vec![],
            slots: vec![],
        };
        for key in &m.keys {
            if let Some(e) = &m.events {
                if let Some(i) = m.key_predicate {
                    let ty = *e.columns.get(key).ok_or_else(invalid)?;
                    let param = ty.comparison_type();
                    b.filter(key, "=", param, Slot::Predicate(i, param));
                } else {
                    let param = e.dimension_type.comparison_type();
                    b.filter(key, "=", param, Slot::Dimension(param));
                }
            } else {
                // ClickHouse needs a concrete wire type in the SQL template.
                let ty = m
                    .key_types
                    .get(key)
                    .copied()
                    .or_else(|| (dialect == Dialect::ClickHouse).then_some(Type::Text));
                b.filter(
                    key,
                    "=",
                    ty.unwrap_or_default(),
                    Slot::Key(key.clone(), ty, m.key_predicate),
                );
            }
        }
        for (key, value) in &cfg.scope {
            b.filter(key, "=", Type::of(value)?, Slot::Constant(value.clone()));
        }
        Ok(b)
    }
    fn filter(&mut self, key: &str, op: &str, ty: Type, slot: Slot) {
        let col = if matches!(slot, Slot::Key(_, None, _)) {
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
            reduce: None,
        }
    }
}

pub(super) struct Template {
    sql: String,
    slots: Vec<Slot>,
    pub aggregate: Option<String>,
    // SQL returns one projected value per matching row for a Codel reduction.
    pub reduce: Option<Type>,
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

    pub fn events(cfg: &Config, m: &Mapping, q: &FeatureQuery) -> Result<Self> {
        let e = m.events.as_ref().ok_or_else(invalid)?;
        if m.key_predicate.is_none() && m.keys[0] != q.dimension {
            return Err(invalid());
        }
        let mut b = Builder::new(cfg, m)?;
        let mut reduce = None;
        let mut projection = if q.method == "COUNT" {
            "COUNT(*)".into()
        } else {
            let field = q.field.as_deref().ok_or_else(invalid)?;
            let ty = *e.columns.get(field).ok_or_else(invalid)?;
            match q.method.as_str() {
                // DECIMAL values can be distinct in SQL but equal after
                // conversion to the binary64 values observed by Codel.
                "DISTINCT" if ty == Type::Number => {
                    reduce = Some(ty);
                    b.dialect.quote(field)
                }
                "DISTINCT" => b.dialect.aggregate("DISTINCT", field, ty)?,
                "MIN" | "MAX" if ty == Type::Integer => {
                    b.dialect.aggregate(&q.method, field, ty)?
                }
                "MIN" | "MAX" | "SUM" | "AVG" | "STDDEV" | "MEDIAN" | "PERCENTILE"
                    if ty.numeric() =>
                {
                    reduce = Some(ty);
                    b.dialect.quote(field)
                }
                _ => return Err(invalid()),
            }
        };
        // Push every condition or reject the binding. Partial aggregation
        // cannot be repaired after the database has discarded source rows.
        let window_start = b.predicates.len();
        if q.window.is_some_and(|w| w.is_civil()) {
            b.filter(&e.timestamp, ">=", Type::Integer, Slot::Boundary("start"));
            b.filter(&e.timestamp, "<", Type::Integer, Slot::Boundary("end"));
        } else {
            if let Some(seconds) = q.window_seconds() {
                b.filter(&e.timestamp, ">=", Type::Integer, Slot::Start(seconds));
            }
            b.filter(&e.timestamp, "<", Type::Integer, Slot::Cutoff);
        }
        // Preserve malformed matching rows through the window filter. A future
        // publication hides even a corrupt event timestamp. SQLite INTEGER
        // affinity alone does not guarantee an integer storage class.
        let window = b.predicates.split_off(window_start).join(" AND ");
        let bad_time = |name: &str| {
            let col = b.dialect.quote(name);
            if b.dialect == Dialect::Sqlite {
                format!("typeof({col}) <> 'integer'")
            } else {
                format!("{col} IS NULL")
            }
        };
        let bad_event = bad_time(&e.timestamp);
        let visible = format!("({bad_event} OR ({window}))");
        let mut flag = String::new();
        if let Some(col) = &e.available_at {
            let bad_publication = bad_time(col);
            let column = b.dialect.quote(col);
            b.slots.push(Slot::Cutoff);
            let cutoff = b.dialect.parameter(b.slots.len(), Type::Integer);
            b.predicates.push(format!(
                "({bad_publication} OR ({visible} AND {column} <= {cutoff}))"
            ));
            flag.push_str(&format!(" WHEN {bad_publication} THEN 3"));
        } else {
            b.predicates.push(visible);
        }
        flag.push_str(&format!(" WHEN {bad_event} THEN 2"));
        // MIN/MAX must check every candidate, including values SQLite
        // would silently discard by sorting different storage classes.
        if let Some(name) = q.field.as_ref().filter(|_| q.method != "COUNT") {
            let col = b.dialect.quote(name);
            let ty = *e.columns.get(name).ok_or_else(invalid)?;
            if b.dialect == Dialect::Sqlite {
                flag.push_str(&format!(" WHEN {} THEN 1", ty.sqlite_invalid(&col)));
            } else if ty == Type::Integer {
                let max = codel_lang::MAX_INT;
                flag.push_str(&format!(" WHEN {col} NOT BETWEEN -{max} AND {max} THEN 1"));
            }
        }
        let mut checks = Vec::new();
        if m.key_predicate.is_some() {
            checks.push(e.dimension_type.invalid_predicate(b.dialect, &q.dimension));
            let param = e.dimension_type.comparison_type();
            b.filter(&q.dimension, "=", param, Slot::Dimension(param));
        }
        for (i, filter) in q.predicates.iter().enumerate() {
            if Some(i) == m.key_predicate {
                continue;
            }
            // Repeated conjuncts use a single SQL slot. Keep the original
            // index to bind later fact operands from the observation.
            if q.predicates[..i].contains(filter) {
                continue;
            }
            let [field] = filter.path.as_slice() else {
                return Err(invalid());
            };
            let ty = *e.columns.get(field).ok_or_else(invalid)?;
            checks.push(ty.invalid_predicate(b.dialect, field));
            let op = match filter.op {
                Operator::Eq => "=",
                Operator::Ne => "<>",
                Operator::Lt if ty.numeric() => "<",
                Operator::Le if ty.numeric() => "<=",
                Operator::Gt if ty.numeric() => ">",
                Operator::Ge if ty.numeric() => ">=",
                _ => return Err(err("E_BINDING", "unsupported SQL predicate")),
            };
            let ty = ty.comparison_type();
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
        // An access key is the first logical predicate. SQL can coerce
        // or discard malformed keys even before the window and filters run.
        // Keep physical scope predicates outside this diagnostic branch.
        let bad_key = e
            .columns
            .get(&m.keys[0])
            .and_then(|ty| ty.invalid_predicate(b.dialect, &m.keys[0]));
        if let Some(bad) = &bad_key {
            b.predicates[0] = format!("({} OR {bad})", b.predicates[0]);
        }
        if bad_key.is_some() || checks.iter().any(Option::is_some) {
            // A malformed filter value is an error only if the dimension
            // and all preceding filters match. Keep diagnostic rows even
            // outside the time window. Preserve positional parameter order.
            let filters = b.predicates.split_off(window_start + 1);
            let time = b.predicates.pop().ok_or_else(invalid)?;
            let malformed = bad_key
                .iter()
                .chain(checks.iter().flatten())
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(" OR ");
            b.predicates.push(format!("({time} OR {malformed})"));
            let mut passes = String::from("CASE");
            if let Some(bad) = bad_key {
                passes.push_str(&format!(" WHEN {bad} THEN 1"));
            }
            for (bad, test) in checks.iter().zip(filters) {
                if let Some(bad) = bad {
                    passes.push_str(&format!(" WHEN {bad} THEN 1"));
                }
                passes.push_str(&format!(" WHEN NOT COALESCE(({test}), FALSE) THEN 0"));
            }
            passes.push_str(" ELSE 1 END = 1");
            b.predicates.push(passes);
            flag.insert_str(0, &format!(" WHEN {malformed} THEN 4"));
        }
        let mut flag = format!("CASE{flag} ELSE 0 END");
        if reduce.is_none() {
            flag = format!("COALESCE(MAX({flag}), 0)");
        }
        // Guard decoding as well as reduction. An invalid timestamp must
        // win even if the retained diagnostic row contains an oversized int.
        if reduce.is_some() || matches!(q.method.as_str(), "MIN" | "MAX") {
            projection = format!("CASE WHEN {flag} = 0 THEN {projection} END");
        }
        projection.push_str(&format!(", {flag}"));
        let mut template = b.finish(projection, String::new(), Some(q.method.clone()));
        template.reduce = reduce;
        Ok(template)
    }

    pub fn bind(&self, c: &Call) -> Result<(&str, Vec<V>)> {
        let mut values = Vec::with_capacity(self.slots.len());
        for slot in &self.slots {
            let v = match slot {
                Slot::Key(key, ty, index) => {
                    let value = if c.kind == "feature" {
                        index.map_or(&c.args["dimension"], |i| &c.args["filters"][i][2])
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
                Slot::Boundary(key) => {
                    json!(c.args["window_bounds"][*key].as_i64().ok_or_else(invalid)?)
                }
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
        ("COUNT" | "DISTINCT", [n]) => {
            codel_lang::integer(n.as_u64().ok_or_else(invalid)? as i128)?
        }
        ("MIN" | "MAX", [V::Null]) => V::Null,
        ("MIN" | "MAX", [n]) => codel_lang::integer(i128::from(n.as_i64().ok_or_else(invalid)?))?,
        _ => return Err(invalid()),
    };
    Ok(json!({"aggregate":method,"value":value}))
}
