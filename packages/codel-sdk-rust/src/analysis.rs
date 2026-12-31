//! Static policy analysis over compiled Codel expressions and structured declarations.
//!
//! Provides:
//! 1. Rule/row conflict detection (`conflicts`)
//! 2. Redundant rule/row detection (`redundant`)
//! 3. Unreachable rule/row detection (`unreachable`) with `provable` vs `uncertain` certainty
//! 4. Policy dependency graph (`dependency_graph`) with direct and transitive edges + `vars.*` flow
//! 5. Change impact analysis (`change_impact`) across baseline and candidate policies
//! 6. Boundary test case generation (`generate_boundary_cases`) from compiled expressions
use crate::{err, Policy, Result, Unbound, Value};
use codel_lang::{
    items, pairs, text, Expression as E, Operator as Op, Part, Program,
    UnaryOperator::{Negate, Not},
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const MAX_DNF_CLAUSES: usize = 64;
const MAX_SMALL_INT_RANGE: i64 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tri {
    True,
    False,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ScalarVal {
    Str(String),
    Bool(bool),
}

impl ScalarVal {
    pub(crate) fn from_json(v: &Value) -> Option<Self> {
        match v {
            Value::String(s) => Some(Self::Str(s.clone())),
            Value::Bool(b) => Some(Self::Bool(*b)),
            _ => None,
        }
    }
}

/// Ordered numeric representation that avoids NaN/signed-zero pitfalls.
#[derive(Debug, Clone, Copy)]
pub(crate) struct OrdNum(pub(crate) f64);

impl OrdNum {
    pub(crate) fn new(v: f64) -> Option<Self> {
        v.is_finite()
            .then_some(Self(if v == 0.0 { 0.0 } else { v }))
    }
}

impl PartialEq for OrdNum {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl Eq for OrdNum {}
impl PartialOrd for OrdNum {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for OrdNum {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NumOp {
    Lt(OrdNum),
    Le(OrdNum),
    Gt(OrdNum),
    Ge(OrdNum),
    Eq(OrdNum),
    Ne(OrdNum),
    In(Vec<OrdNum>),
    NotIn(Vec<OrdNum>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ScalarOp {
    Eq(ScalarVal),
    Ne(ScalarVal),
    In(Vec<ScalarVal>),
    NotIn(Vec<ScalarVal>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Atom {
    Numeric { path: String, op: NumOp },
    Scalar { path: String, op: ScalarOp },
    Exists { path: String, positive: bool },
    NullCheck { path: String, is_null: bool },
    Opaque { key: String, negated: bool },
}

impl Atom {
    fn has_exists(&self) -> bool {
        matches!(self, Self::Exists { .. })
    }

    fn negate(&self) -> Option<Self> {
        match self {
            Self::Numeric { path, op } => {
                let inv = match op {
                    NumOp::Lt(n) => NumOp::Ge(*n),
                    NumOp::Le(n) => NumOp::Gt(*n),
                    NumOp::Gt(n) => NumOp::Le(*n),
                    NumOp::Ge(n) => NumOp::Lt(*n),
                    NumOp::Eq(n) => NumOp::Ne(*n),
                    NumOp::Ne(n) => NumOp::Eq(*n),
                    NumOp::In(vs) => NumOp::NotIn(vs.clone()),
                    NumOp::NotIn(vs) => NumOp::In(vs.clone()),
                };
                Some(Self::Numeric {
                    path: path.clone(),
                    op: inv,
                })
            }
            Self::Scalar { path, op } => {
                let inv = match op {
                    ScalarOp::Eq(v) => ScalarOp::Ne(v.clone()),
                    ScalarOp::Ne(v) => ScalarOp::Eq(v.clone()),
                    ScalarOp::In(vs) => ScalarOp::NotIn(vs.clone()),
                    ScalarOp::NotIn(vs) => ScalarOp::In(vs.clone()),
                };
                Some(Self::Scalar {
                    path: path.clone(),
                    op: inv,
                })
            }
            Self::Exists { path, positive } => Some(Self::Exists {
                path: path.clone(),
                positive: !positive,
            }),
            Self::NullCheck { path, is_null } => Some(Self::NullCheck {
                path: path.clone(),
                is_null: !is_null,
            }),
            Self::Opaque { key, negated } => Some(Self::Opaque {
                key: key.clone(),
                negated: !negated,
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Formula {
    True,
    False,
    Atom(Atom),
    Not(Box<Formula>),
    All(Vec<Formula>),
    Any(Vec<Formula>),
}

impl Formula {
    fn has_exists(&self) -> bool {
        match self {
            Self::True | Self::False => false,
            Self::Atom(a) => a.has_exists(),
            Self::Not(f) => f.has_exists(),
            Self::All(fs) | Self::Any(fs) => fs.iter().any(Self::has_exists),
        }
    }

    fn contains_opaque(&self) -> bool {
        match self {
            Self::True | Self::False => false,
            Self::Atom(Atom::Opaque { .. }) => true,
            Self::Atom(_) => false,
            Self::Not(f) => f.contains_opaque(),
            Self::All(fs) | Self::Any(fs) => fs.iter().any(Self::contains_opaque),
        }
    }

    fn is_definitely_true(&self) -> bool {
        matches!(self, Self::True)
    }

    fn is_definitely_false(&self) -> bool {
        matches!(self, Self::False)
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct NumericDomain {
    pub(crate) is_int: bool,
    pub(crate) lo: Option<(OrdNum, bool)>,
    pub(crate) hi: Option<(OrdNum, bool)>,
    pub(crate) allowed: Option<BTreeSet<OrdNum>>,
    pub(crate) excluded: BTreeSet<OrdNum>,
}

impl NumericDomain {
    fn new(is_int: bool) -> Self {
        Self {
            is_int,
            ..Default::default()
        }
    }

    fn tighten_lo(&mut self, n: OrdNum, inc: bool) {
        let (bound, inc) = if self.is_int && n.0.fract() == 0.0 && !inc {
            match OrdNum::new(n.0 + 1.0) {
                Some(next) if (n.0.abs() as i64) < codel_lang::MAX_INT => (next, true),
                _ => (n, inc),
            }
        } else if self.is_int && n.0.fract() != 0.0 {
            match OrdNum::new(n.0.ceil()) {
                Some(next) => (next, true),
                None => (n, inc),
            }
        } else {
            (n, inc)
        };
        match self.lo {
            None => self.lo = Some((bound, inc)),
            Some((prev, prev_inc)) => {
                if bound > prev || (bound == prev && prev_inc && !inc) {
                    self.lo = Some((bound, inc));
                }
            }
        }
    }

    fn tighten_hi(&mut self, n: OrdNum, inc: bool) {
        let (bound, inc) = if self.is_int && n.0.fract() == 0.0 && !inc {
            match OrdNum::new(n.0 - 1.0) {
                Some(prev) if (n.0.abs() as i64) < codel_lang::MAX_INT => (prev, true),
                _ => (n, inc),
            }
        } else if self.is_int && n.0.fract() != 0.0 {
            match OrdNum::new(n.0.floor()) {
                Some(prev) => (prev, true),
                None => (n, inc),
            }
        } else {
            (n, inc)
        };
        match self.hi {
            None => self.hi = Some((bound, inc)),
            Some((prev, prev_inc)) => {
                if bound < prev || (bound == prev && prev_inc && !inc) {
                    self.hi = Some((bound, inc));
                }
            }
        }
    }

    fn apply(&mut self, op: &NumOp) {
        match op {
            NumOp::Lt(n) => self.tighten_hi(*n, false),
            NumOp::Le(n) => self.tighten_hi(*n, true),
            NumOp::Gt(n) => self.tighten_lo(*n, false),
            NumOp::Ge(n) => self.tighten_lo(*n, true),
            NumOp::Eq(n) => {
                self.tighten_lo(*n, true);
                self.tighten_hi(*n, true);
                let set = BTreeSet::from([*n]);
                self.allowed = Some(match self.allowed.take() {
                    Some(prev) => prev.intersection(&set).copied().collect(),
                    None => set,
                });
            }
            NumOp::Ne(n) => {
                self.excluded.insert(*n);
            }
            NumOp::In(vs) => {
                let set: BTreeSet<_> = vs.iter().copied().collect();
                self.allowed = Some(match self.allowed.take() {
                    Some(prev) => prev.intersection(&set).copied().collect(),
                    None => set,
                });
            }
            NumOp::NotIn(vs) => {
                self.excluded.extend(vs.iter().copied());
            }
        }
    }

    pub(crate) fn allows(&self, n: OrdNum) -> bool {
        if self.is_int && n.0.fract() != 0.0 {
            return false;
        }
        if let Some((lo, inc)) = self.lo {
            if n < lo || (n == lo && !inc) {
                return false;
            }
        }
        if let Some((hi, inc)) = self.hi {
            if n > hi || (n == hi && !inc) {
                return false;
            }
        }
        if self.excluded.contains(&n) {
            return false;
        }
        if let Some(allowed) = &self.allowed {
            if !allowed.contains(&n) {
                return false;
            }
        }
        true
    }

    pub(crate) fn is_empty(&self) -> bool {
        if let Some(allowed) = &self.allowed {
            return !allowed.iter().any(|&v| self.allows(v));
        }
        if let (Some((lo, lo_inc)), Some((hi, hi_inc))) = (self.lo, self.hi) {
            if lo > hi {
                return true;
            }
            if lo == hi {
                if !lo_inc || !hi_inc {
                    return true;
                }
                if self.is_int && lo.0.fract() != 0.0 {
                    return true;
                }
                if self.excluded.contains(&lo) {
                    return true;
                }
            }
            if self.is_int && lo.0.fract() == 0.0 && hi.0.fract() == 0.0 {
                let start = lo.0 as i64 + i64::from(!lo_inc);
                let end = hi.0 as i64 - i64::from(!hi_inc);
                if start > end {
                    return true;
                }
                if end - start <= MAX_SMALL_INT_RANGE {
                    return !(start..=end).any(|i| {
                        OrdNum::new(i as f64).is_some_and(|n| !self.excluded.contains(&n))
                    });
                }
            }
        }
        false
    }

    fn satisfies_atom(&self, op: &NumOp) -> bool {
        if let Some(allowed) = &self.allowed {
            let candidates: Vec<_> = allowed
                .iter()
                .copied()
                .filter(|&v| self.allows(v))
                .collect();
            return !candidates.is_empty()
                && candidates.iter().all(|&v| {
                    let mut single = NumericDomain::new(self.is_int);
                    single.apply(op);
                    single.allows(v)
                });
        }
        match op {
            NumOp::Lt(n) => self.hi.is_some_and(|(h, inc)| h < *n || (h == *n && !inc)),
            NumOp::Le(n) => self.hi.is_some_and(|(h, _)| h <= *n),
            NumOp::Gt(n) => self.lo.is_some_and(|(l, inc)| l > *n || (l == *n && !inc)),
            NumOp::Ge(n) => self.lo.is_some_and(|(l, _)| l >= *n),
            NumOp::Eq(n) => {
                self.lo == Some((*n, true))
                    && self.hi == Some((*n, true))
                    && !self.excluded.contains(n)
            }
            NumOp::Ne(n) => self.excluded.contains(n) || !self.allows(*n),
            NumOp::In(vs) => {
                let set: BTreeSet<_> = vs.iter().copied().collect();
                if let (Some((lo, true)), Some((hi, true))) = (self.lo, self.hi) {
                    if self.is_int
                        && lo.0.fract() == 0.0
                        && hi.0.fract() == 0.0
                        && (hi.0 as i64 - lo.0 as i64) <= MAX_SMALL_INT_RANGE
                    {
                        let lo_i = lo.0 as i64;
                        let hi_i = hi.0 as i64;
                        return (lo_i..=hi_i).all(|i| {
                            OrdNum::new(i as f64)
                                .is_some_and(|n| !self.allows(n) || set.contains(&n))
                        });
                    }
                }
                false
            }
            NumOp::NotIn(vs) => vs.iter().all(|v| !self.allows(*v)),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ScalarDomain {
    pub(crate) is_bool: bool,
    pub(crate) allowed: Option<BTreeSet<ScalarVal>>,
    pub(crate) excluded: BTreeSet<ScalarVal>,
}

impl ScalarDomain {
    fn new(is_bool: bool) -> Self {
        Self {
            is_bool,
            ..Default::default()
        }
    }

    fn apply(&mut self, op: &ScalarOp) {
        match op {
            ScalarOp::Eq(v) => {
                let set = BTreeSet::from([v.clone()]);
                self.allowed = Some(match self.allowed.take() {
                    Some(prev) => prev.intersection(&set).cloned().collect(),
                    None => set,
                });
            }
            ScalarOp::Ne(v) => {
                self.excluded.insert(v.clone());
            }
            ScalarOp::In(vs) => {
                let set: BTreeSet<_> = vs.iter().cloned().collect();
                self.allowed = Some(match self.allowed.take() {
                    Some(prev) => prev.intersection(&set).cloned().collect(),
                    None => set,
                });
            }
            ScalarOp::NotIn(vs) => {
                self.excluded.extend(vs.iter().cloned());
            }
        }
    }

    pub(crate) fn allows(&self, v: &ScalarVal) -> bool {
        if self.excluded.contains(v) {
            return false;
        }
        if let Some(allowed) = &self.allowed {
            return allowed.contains(v);
        }
        true
    }

    pub(crate) fn is_empty(&self) -> bool {
        if let Some(allowed) = &self.allowed {
            return !allowed.iter().any(|v| self.allows(v));
        }
        if self.is_bool {
            return !self.allows(&ScalarVal::Bool(true)) && !self.allows(&ScalarVal::Bool(false));
        }
        false
    }

    fn satisfies_atom(&self, op: &ScalarOp) -> bool {
        let check = |v: &ScalarVal| match op {
            ScalarOp::Eq(t) => v == t,
            ScalarOp::Ne(t) => v != t,
            ScalarOp::In(vs) => vs.contains(v),
            ScalarOp::NotIn(vs) => !vs.contains(v),
        };
        if let Some(allowed) = &self.allowed {
            let live: Vec<_> = allowed.iter().filter(|v| self.allows(v)).collect();
            return !live.is_empty() && live.into_iter().all(check);
        }
        if self.is_bool {
            let live: Vec<_> = [ScalarVal::Bool(true), ScalarVal::Bool(false)]
                .into_iter()
                .filter(|v| self.allows(v))
                .collect();
            return !live.is_empty() && live.iter().all(check);
        }
        match op {
            ScalarOp::Ne(v) => self.excluded.contains(v),
            ScalarOp::NotIn(vs) => vs.iter().all(|v| self.excluded.contains(v)),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ClauseDomain {
    pub(crate) numeric: BTreeMap<String, NumericDomain>,
    pub(crate) scalar: BTreeMap<String, ScalarDomain>,
    pub(crate) exists: BTreeMap<String, bool>,
    pub(crate) is_null: BTreeMap<String, bool>,
    pub(crate) opaque: BTreeMap<String, bool>,
    pub(crate) contradiction: bool,
    pub(crate) has_opaque: bool,
}

impl ClauseDomain {
    pub(crate) fn from_atoms(p: &Program, atoms: &[Atom]) -> Self {
        let mut d = Self::default();
        for atom in atoms {
            d.add(p, atom);
            if d.contradiction {
                return d;
            }
        }
        d
    }

    fn add(&mut self, p: &Program, atom: &Atom) {
        match atom {
            Atom::Numeric { path, op } => {
                if self.is_null.get(path) == Some(&true) || self.exists.get(path) == Some(&false) {
                    self.contradiction = true;
                    return;
                }
                if self.scalar.contains_key(path) {
                    // Different scalar type compared on same path in same clause
                    self.has_opaque = true;
                }
                let dom = self
                    .numeric
                    .entry(path.clone())
                    .or_insert_with(|| NumericDomain::new(is_integer_path(p, path)));
                dom.apply(op);
                if dom.is_empty() {
                    self.contradiction = true;
                }
            }
            Atom::Scalar { path, op } => {
                let is_bool = match op {
                    ScalarOp::Eq(ScalarVal::Bool(_)) | ScalarOp::Ne(ScalarVal::Bool(_)) => true,
                    ScalarOp::In(vs) | ScalarOp::NotIn(vs) => {
                        vs.iter().any(|v| matches!(v, ScalarVal::Bool(_)))
                    }
                    _ => false,
                };
                if self.is_null.get(path) == Some(&true) || self.exists.get(path) == Some(&false) {
                    self.contradiction = true;
                    return;
                }
                let dom = self
                    .scalar
                    .entry(path.clone())
                    .or_insert_with(|| ScalarDomain::new(is_bool || is_bool_path(p, path)));
                if is_bool {
                    dom.is_bool = true;
                }
                dom.apply(op);
                if dom.is_empty() {
                    self.contradiction = true;
                }
            }
            Atom::Exists { path, positive } => {
                if let Some(&prev) = self.exists.get(path) {
                    if prev != *positive {
                        self.contradiction = true;
                        return;
                    }
                }
                if !*positive
                    && (self.numeric.contains_key(path)
                        || self.scalar.contains_key(path)
                        || self.is_null.get(path) == Some(&false)
                        || is_required_path(p, path))
                {
                    self.contradiction = true;
                    return;
                }
                self.exists.insert(path.clone(), *positive);
            }
            Atom::NullCheck { path, is_null } => {
                if let Some(&prev) = self.is_null.get(path) {
                    if prev != *is_null {
                        self.contradiction = true;
                        return;
                    }
                }
                if *is_null
                    && (self.numeric.contains_key(path)
                        || self.scalar.contains_key(path)
                        || is_required_path(p, path))
                {
                    self.contradiction = true;
                    return;
                }
                self.is_null.insert(path.clone(), *is_null);
            }
            Atom::Opaque { key, negated } => {
                self.has_opaque = true;
                if let Some(&prev) = self.opaque.get(key) {
                    if prev != *negated {
                        self.contradiction = true;
                        return;
                    }
                }
                self.opaque.insert(key.clone(), *negated);
            }
        }
    }

    fn implies_atom(&self, p: &Program, atom: &Atom) -> bool {
        match atom {
            Atom::Numeric { path, op } => {
                self.numeric.get(path).is_some_and(|d| d.satisfies_atom(op))
            }
            Atom::Scalar { path, op } => {
                self.scalar.get(path).is_some_and(|d| d.satisfies_atom(op))
            }
            Atom::Exists { path, positive } => {
                if self.exists.get(path) == Some(positive) {
                    return true;
                }
                if *positive {
                    self.numeric.contains_key(path)
                        || self.scalar.contains_key(path)
                        || is_required_path(p, path)
                } else {
                    false
                }
            }
            Atom::NullCheck { path, is_null } => {
                if self.is_null.get(path) == Some(is_null) {
                    return true;
                }
                if !*is_null {
                    self.numeric.contains_key(path)
                        || self.scalar.contains_key(path)
                        || is_required_path(p, path)
                } else {
                    false
                }
            }
            Atom::Opaque { key, negated } => self.opaque.get(key) == Some(negated),
        }
    }

    fn implies_clause(&self, p: &Program, other: &[Atom]) -> bool {
        other.iter().all(|a| self.implies_atom(p, a))
    }
}

fn input_field_meta<'a>(p: &'a Program, path: &str) -> (Option<&'a Value>, bool) {
    let Some(rest) = path.strip_prefix("facts.") else {
        return (None, false);
    };
    let mut node = &p.input;
    let mut required = true;
    for part in rest.split('.') {
        if part.starts_with('[') {
            return (None, false);
        }
        let Some(field) = node["fields"].get(part) else {
            return (None, false);
        };
        if field["required"] != true {
            required = false;
        }
        node = field;
    }
    (Some(node), required)
}

pub(crate) fn is_integer_path(p: &Program, path: &str) -> bool {
    if path == "total_score" {
        return true;
    }
    if let Some(name) = path.strip_prefix("feature.") {
        return p.feature_types.get(name).is_some_and(|t| t == "INTEGER");
    }
    input_field_meta(p, path)
        .0
        .is_some_and(|f| f["type"] == "INTEGER")
}

pub(crate) fn is_bool_path(p: &Program, path: &str) -> bool {
    if let Some(name) = path.strip_prefix("feature.") {
        return p.feature_types.get(name).is_some_and(|t| t == "BOOLEAN");
    }
    input_field_meta(p, path)
        .0
        .is_some_and(|f| f["type"] == "BOOLEAN")
}

pub(crate) fn is_required_path(p: &Program, path: &str) -> bool {
    if path == "total_score" {
        return true;
    }
    input_field_meta(p, path).1
}

fn literal_num(e: &E) -> Option<OrdNum> {
    match e {
        E::Literal(v) => v.as_f64().and_then(OrdNum::new),
        E::Unary(Negate, inner) => match inner.as_ref() {
            E::Literal(v) => v.as_f64().and_then(|n| OrdNum::new(-n)),
            _ => None,
        },
        _ => None,
    }
}

fn literal_scalar(e: &E) -> Option<ScalarVal> {
    match e {
        E::Literal(v) => ScalarVal::from_json(v),
        _ => None,
    }
}

fn flip_cmp(op: Op) -> Option<Op> {
    Some(match op {
        Op::Lt => Op::Gt,
        Op::Le => Op::Ge,
        Op::Gt => Op::Lt,
        Op::Ge => Op::Le,
        Op::Eq => Op::Eq,
        Op::Ne => Op::Ne,
        _ => return None,
    })
}

fn field_path(e: &E) -> Option<String> {
    let E::FieldAccess(parts) = e else {
        return None;
    };
    Some(parts.join(".").replace(".[", "["))
}

fn compile_expr(e: &E) -> Formula {
    match e {
        E::Literal(Value::Bool(true)) => Formula::True,
        E::Literal(Value::Bool(false)) => Formula::False,
        E::Unary(Not, inner) => Formula::Not(Box::new(compile_expr(inner))),
        E::Binary(l, Op::And, r) => {
            let mut fs = Vec::new();
            for f in [compile_expr(l), compile_expr(r)] {
                match f {
                    Formula::True => {}
                    Formula::False => return Formula::False,
                    Formula::All(sub) => fs.extend(sub),
                    other => fs.push(other),
                }
            }
            match fs.len() {
                0 => Formula::True,
                1 => fs.pop().unwrap(),
                _ => Formula::All(fs),
            }
        }
        E::Binary(l, Op::Or, r) => {
            let mut fs = Vec::new();
            for f in [compile_expr(l), compile_expr(r)] {
                match f {
                    Formula::False => {}
                    Formula::True => return Formula::True,
                    Formula::Any(sub) => fs.extend(sub),
                    other => fs.push(other),
                }
            }
            match fs.len() {
                0 => Formula::False,
                1 => fs.pop().unwrap(),
                _ => Formula::Any(fs),
            }
        }
        E::Call(name, args) if name == "exists" && args.len() == 1 => {
            if let Some(path) = field_path(&args[0]) {
                return Formula::Atom(Atom::Exists {
                    path,
                    positive: true,
                });
            }
            Formula::Atom(Atom::Opaque {
                key: e.render(),
                negated: false,
            })
        }
        E::Binary(l, op @ (Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge), r) => {
            // Null comparisons
            if matches!(**r, E::Literal(Value::Null)) {
                if let Some(path) = field_path(l) {
                    if matches!(op, Op::Eq | Op::Ne) {
                        return Formula::Atom(Atom::NullCheck {
                            path,
                            is_null: *op == Op::Eq,
                        });
                    }
                }
            }
            if matches!(**l, E::Literal(Value::Null)) {
                if let Some(path) = field_path(r) {
                    if matches!(op, Op::Eq | Op::Ne) {
                        return Formula::Atom(Atom::NullCheck {
                            path,
                            is_null: *op == Op::Eq,
                        });
                    }
                }
            }
            // Field op Literal or Literal op Field
            let pair = if let Some(path) = field_path(l) {
                Some((path, *op, r.as_ref()))
            } else if let (Some(path), Some(flipped)) = (field_path(r), flip_cmp(*op)) {
                Some((path, flipped, l.as_ref()))
            } else {
                None
            };
            if let Some((path, cmp, lit)) = pair {
                if let Some(n) = literal_num(lit) {
                    let nop = match cmp {
                        Op::Lt => NumOp::Lt(n),
                        Op::Le => NumOp::Le(n),
                        Op::Gt => NumOp::Gt(n),
                        Op::Ge => NumOp::Ge(n),
                        Op::Eq => NumOp::Eq(n),
                        Op::Ne => NumOp::Ne(n),
                        _ => unreachable!(),
                    };
                    return Formula::Atom(Atom::Numeric { path, op: nop });
                }
                if let Some(s) = literal_scalar(lit) {
                    match cmp {
                        Op::Eq => {
                            return Formula::Atom(Atom::Scalar {
                                path,
                                op: ScalarOp::Eq(s),
                            });
                        }
                        Op::Ne => {
                            return Formula::Atom(Atom::Scalar {
                                path,
                                op: ScalarOp::Ne(s),
                            });
                        }
                        _ => {}
                    }
                }
            }
            // Symmetric key for opaque == / !=
            let key = if matches!(op, Op::Eq | Op::Ne) {
                let mut a = l.render();
                let mut b = r.render();
                if a > b {
                    std::mem::swap(&mut a, &mut b);
                }
                return Formula::Atom(Atom::Opaque {
                    key: format!("{a} == {b}"),
                    negated: *op == Op::Ne,
                });
            } else {
                e.render()
            };
            Formula::Atom(Atom::Opaque {
                key,
                negated: false,
            })
        }
        E::Binary(l, op @ (Op::In | Op::NotIn), r) => {
            if let (Some(path), E::Literal(Value::Array(arr))) = (field_path(l), r.as_ref()) {
                if !arr.is_empty() && arr.iter().all(|v| v.is_number()) {
                    let nums: Option<Vec<_>> = arr
                        .iter()
                        .map(|v| v.as_f64().and_then(OrdNum::new))
                        .collect();
                    if let Some(nums) = nums {
                        let nop = if *op == Op::In {
                            NumOp::In(nums)
                        } else {
                            NumOp::NotIn(nums)
                        };
                        return Formula::Atom(Atom::Numeric { path, op: nop });
                    }
                }
                if !arr.is_empty() && arr.iter().all(|v| v.is_string() || v.is_boolean()) {
                    let vals: Option<Vec<_>> = arr.iter().map(ScalarVal::from_json).collect();
                    if let Some(vals) = vals {
                        let sop = if *op == Op::In {
                            ScalarOp::In(vals)
                        } else {
                            ScalarOp::NotIn(vals)
                        };
                        return Formula::Atom(Atom::Scalar { path, op: sop });
                    }
                }
            }
            let negated = *op == Op::NotIn;
            let key = if negated {
                format!("{} in {}", l.render(), r.render())
            } else {
                e.render()
            };
            Formula::Atom(Atom::Opaque { key, negated })
        }
        E::FieldAccess(_) => {
            if let Some(path) = field_path(e) {
                Formula::Atom(Atom::Scalar {
                    path,
                    op: ScalarOp::Eq(ScalarVal::Bool(true)),
                })
            } else {
                Formula::Atom(Atom::Opaque {
                    key: e.render(),
                    negated: false,
                })
            }
        }
        _ => Formula::Atom(Atom::Opaque {
            key: e.render(),
            negated: false,
        }),
    }
}

pub(crate) fn compile_when(p: &Program, when: &Value) -> Formula {
    if when.is_null() {
        return Formula::True;
    }
    if let Some(s) = when.as_str() {
        return match p.expressions.get(s) {
            Some(expr) => compile_expr(expr),
            None => Formula::Atom(Atom::Opaque {
                key: s.to_owned(),
                negated: false,
            }),
        };
    }
    if let Some(obj) = when.as_object() {
        if let Some(arr) = obj.get("all").and_then(Value::as_array) {
            let mut fs = Vec::new();
            for item in arr {
                match compile_when(p, item) {
                    Formula::True => {}
                    Formula::False => return Formula::False,
                    Formula::All(sub) => fs.extend(sub),
                    other => fs.push(other),
                }
            }
            return match fs.len() {
                0 => Formula::True,
                1 => fs.pop().unwrap(),
                _ => Formula::All(fs),
            };
        }
        if let Some(arr) = obj.get("any").and_then(Value::as_array) {
            let mut fs = Vec::new();
            for item in arr {
                match compile_when(p, item) {
                    Formula::False => {}
                    Formula::True => return Formula::True,
                    Formula::Any(sub) => fs.extend(sub),
                    other => fs.push(other),
                }
            }
            return match fs.len() {
                0 => Formula::False,
                1 => fs.pop().unwrap(),
                _ => Formula::Any(fs),
            };
        }
        if let Some(arr) = obj.get("not").and_then(Value::as_array) {
            if let Some(first) = arr.first() {
                return Formula::Not(Box::new(compile_when(p, first)));
            }
        }
    }
    Formula::Atom(Atom::Opaque {
        key: when.to_string(),
        negated: false,
    })
}

/// Convert formula to bounded DNF (list of conjunctive clauses).
/// Returns `None` if short-circuit safety forbids pushing negation inside `exists(...)`
/// or if expansion exceeds `MAX_DNF_CLAUSES`.
pub(crate) fn to_dnf(f: &Formula, negated: bool) -> Option<Vec<Vec<Atom>>> {
    match f {
        Formula::True => Some(if negated { vec![] } else { vec![vec![]] }),
        Formula::False => Some(if negated { vec![vec![]] } else { vec![] }),
        Formula::Atom(a) => {
            let atom = if negated { a.negate()? } else { a.clone() };
            Some(vec![vec![atom]])
        }
        Formula::Not(inner) => to_dnf(inner, !negated),
        Formula::All(fs) => {
            if negated && fs.iter().any(Formula::has_exists) {
                return None;
            }
            if negated {
                dnf_or(fs, true)
            } else {
                dnf_and(fs, false)
            }
        }
        Formula::Any(fs) => {
            if negated && fs.iter().any(Formula::has_exists) {
                return None;
            }
            if negated {
                dnf_and(fs, true)
            } else {
                dnf_or(fs, false)
            }
        }
    }
}

fn dnf_or(fs: &[Formula], negated: bool) -> Option<Vec<Vec<Atom>>> {
    let mut out = Vec::new();
    for f in fs {
        let clauses = to_dnf(f, negated)?;
        if out.len() + clauses.len() > MAX_DNF_CLAUSES {
            return None;
        }
        out.extend(clauses);
    }
    Some(out)
}

fn dnf_and(fs: &[Formula], negated: bool) -> Option<Vec<Vec<Atom>>> {
    let mut acc: Vec<Vec<Atom>> = vec![vec![]];
    for f in fs {
        let next = to_dnf(f, negated)?;
        if next.is_empty() {
            return Some(vec![]);
        }
        if acc.len().saturating_mul(next.len()) > MAX_DNF_CLAUSES {
            return None;
        }
        let mut combined = Vec::with_capacity(acc.len() * next.len());
        for a in &acc {
            for b in &next {
                let mut c = a.clone();
                c.extend(b.iter().cloned());
                combined.push(c);
            }
        }
        acc = combined;
    }
    Some(acc)
}

pub(crate) fn is_unsatisfiable(p: &Program, f: &Formula) -> Tri {
    if f.is_definitely_false() {
        return Tri::True;
    }
    if f.is_definitely_true() {
        return Tri::False;
    }
    let Some(clauses) = to_dnf(f, false) else {
        return Tri::Unknown;
    };
    if clauses.is_empty() {
        return Tri::True;
    }
    let mut any_opaque_sat = false;
    for clause in &clauses {
        let dom = ClauseDomain::from_atoms(p, clause);
        if !dom.contradiction {
            if !dom.has_opaque {
                return Tri::False;
            }
            any_opaque_sat = true;
        }
    }
    if any_opaque_sat {
        Tri::Unknown
    } else {
        Tri::True
    }
}

pub(crate) fn implies(p: &Program, a: &Formula, b: &Formula) -> Tri {
    if a.is_definitely_false() || b.is_definitely_true() {
        return Tri::True;
    }
    if a.is_definitely_true() && b.is_definitely_false() {
        return Tri::False;
    }
    let (Some(a_clauses), Some(b_clauses)) = (to_dnf(a, false), to_dnf(b, false)) else {
        return Tri::Unknown;
    };
    if a_clauses.is_empty() {
        return Tri::True;
    }
    if b_clauses.is_empty() {
        return match is_unsatisfiable(p, a) {
            Tri::True => Tri::True,
            Tri::False => Tri::False,
            Tri::Unknown => Tri::Unknown,
        };
    }
    // Check if every satisfiable clause of `a` is subsumed by some clause of `b`.
    let all_subsumed = a_clauses.iter().all(|ac| {
        let dom = ClauseDomain::from_atoms(p, ac);
        dom.contradiction || b_clauses.iter().any(|bc| dom.implies_clause(p, bc))
    });
    if all_subsumed {
        return Tri::True;
    }
    // Also check refutation: `a && !b` unsatisfiable (only safe when neither has opaque exists).
    if !a.has_exists() && !b.has_exists() {
        let check = Formula::All(vec![a.clone(), Formula::Not(Box::new(b.clone()))]);
        match is_unsatisfiable(p, &check) {
            Tri::True => return Tri::True,
            Tri::False => return Tri::False,
            Tri::Unknown => {}
        }
    }
    Tri::Unknown
}

fn equivalent(p: &Program, a: &Formula, b: &Formula) -> Tri {
    let ab = implies(p, a, b);
    let ba = implies(p, b, a);
    match (ab, ba) {
        (Tri::True, Tri::True) => Tri::True,
        (Tri::False, _) | (_, Tri::False) => Tri::False,
        _ => Tri::Unknown,
    }
}

pub(crate) fn co_satisfiable(p: &Program, a: &Formula, b: &Formula) -> Tri {
    if a.is_definitely_false() || b.is_definitely_false() {
        return Tri::False;
    }
    let both = Formula::All(vec![a.clone(), b.clone()]);
    match is_unsatisfiable(p, &both) {
        Tri::True => Tri::False,
        Tri::False => Tri::True,
        Tri::Unknown => {
            if implies(p, a, b) == Tri::True || implies(p, b, a) == Tri::True {
                if !a.contains_opaque() && !b.contains_opaque() {
                    Tri::True
                } else {
                    Tri::Unknown
                }
            } else {
                Tri::Unknown
            }
        }
    }
}

fn rule_effects(rule: &Value) -> Value {
    let mut out = serde_json::Map::new();
    for (k, v) in pairs(rule) {
        if !matches!(k.as_str(), "name" | "id" | "when" | "description") {
            out.insert(k.clone(), v.clone());
        }
    }
    Value::Object(out)
}

fn row_effects(row: &Value) -> Value {
    let mut out = serde_json::Map::new();
    for (k, v) in pairs(row) {
        if !matches!(k.as_str(), "when" | "default" | "description" | "name") {
            out.insert(k.clone(), v.clone());
        }
    }
    Value::Object(out)
}

// ---------------------------------------------------------------------------
// Value-semantic equality / conflict classification (P0-2)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ValueRelation {
    Equivalent,
    ProvableConflict,
    PotentialConflict,
    Unknown,
}

impl ValueRelation {
    fn as_str(self) -> &'static str {
        match self {
            Self::Equivalent => "equivalent",
            Self::ProvableConflict => "provable_conflict",
            Self::PotentialConflict => "potential_conflict",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum SymbolicVal {
    Num(OrdNum),
    Str(String),
    Bool(bool),
    Null,
    /// Pure `facts.*` expression or expression that still references a field.
    PureExpr(String),
    /// Unresolvable expression (`feature.*`, `vars.*`, function call, etc.).
    Opaque,
    Other(Value),
}

impl SymbolicVal {
    fn as_str_part(&self) -> Option<String> {
        match self {
            Self::Str(s) => Some(s.clone()),
            Self::Num(n) => {
                if n.0.fract() == 0.0 && n.0.abs() <= codel_lang::MAX_INT as f64 {
                    Some((n.0 as i64).to_string())
                } else {
                    Some(n.0.to_string())
                }
            }
            Self::Bool(b) => Some(b.to_string()),
            _ => None,
        }
    }

    fn is_concrete(&self) -> bool {
        matches!(
            self,
            Self::Num(_) | Self::Str(_) | Self::Bool(_) | Self::Null | Self::Other(_)
        )
    }

    fn eq_concrete(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Num(a), Self::Num(b)) => a == b,
            (Self::Str(a), Self::Str(b)) => a == b,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Null, Self::Null) => true,
            (Self::Other(a), Self::Other(b)) => crate::same_value(a, b),
            _ => false,
        }
    }
}

fn domain_pinned_value(dom: &ClauseDomain, path: &str) -> Option<SymbolicVal> {
    if dom.is_null.get(path) == Some(&true) {
        return Some(SymbolicVal::Null);
    }
    if let Some(nd) = dom.numeric.get(path) {
        if let (Some((lo, true)), Some((hi, true))) = (nd.lo, nd.hi) {
            if lo == hi && !nd.excluded.contains(&lo) {
                return Some(SymbolicVal::Num(lo));
            }
        }
        if let Some(allowed) = &nd.allowed {
            let live: Vec<_> = allowed.iter().copied().filter(|&v| nd.allows(v)).collect();
            if live.len() == 1 {
                return Some(SymbolicVal::Num(live[0]));
            }
        }
    }
    if let Some(sd) = dom.scalar.get(path) {
        if let Some(allowed) = &sd.allowed {
            let live: Vec<_> = allowed.iter().filter(|v| sd.allows(v)).collect();
            if live.len() == 1 {
                return Some(match live[0] {
                    ScalarVal::Str(s) => SymbolicVal::Str(s.clone()),
                    ScalarVal::Bool(b) => SymbolicVal::Bool(*b),
                });
            }
        } else if sd.is_bool {
            let t = sd.allows(&ScalarVal::Bool(true));
            let f = sd.allows(&ScalarVal::Bool(false));
            if t && !f {
                return Some(SymbolicVal::Bool(true));
            }
            if !t && f {
                return Some(SymbolicVal::Bool(false));
            }
        }
    }
    None
}

fn eval_expr_under_domain(e: &E, dom: &ClauseDomain) -> SymbolicVal {
    match e {
        E::Literal(Value::Null) => SymbolicVal::Null,
        E::Literal(Value::Bool(b)) => SymbolicVal::Bool(*b),
        E::Literal(Value::String(s)) => SymbolicVal::Str(s.clone()),
        E::Literal(Value::Number(n)) => n
            .as_f64()
            .and_then(OrdNum::new)
            .map(SymbolicVal::Num)
            .unwrap_or(SymbolicVal::Opaque),
        E::Literal(v) => SymbolicVal::Other(v.clone()),
        E::FieldAccess(parts) => {
            let path = parts.join(".").replace(".[", "[");
            if let Some(pinned) = domain_pinned_value(dom, &path) {
                return pinned;
            }
            if path.starts_with("facts.") {
                SymbolicVal::PureExpr(path)
            } else {
                SymbolicVal::Opaque
            }
        }
        E::Unary(Negate, inner) => match eval_expr_under_domain(inner, dom) {
            SymbolicVal::Num(n) => OrdNum::new(-n.0)
                .map(SymbolicVal::Num)
                .unwrap_or(SymbolicVal::Opaque),
            SymbolicVal::PureExpr(_) => SymbolicVal::PureExpr(e.render()),
            _ => SymbolicVal::Opaque,
        },
        E::Unary(Not, inner) => match eval_expr_under_domain(inner, dom) {
            SymbolicVal::Bool(b) => SymbolicVal::Bool(!b),
            SymbolicVal::PureExpr(_) => SymbolicVal::PureExpr(e.render()),
            _ => SymbolicVal::Opaque,
        },
        E::Binary(l, op, r) => {
            let lv = eval_expr_under_domain(l, dom);
            let rv = eval_expr_under_domain(r, dom);
            if let (SymbolicVal::Num(a), SymbolicVal::Num(b)) = (&lv, &rv) {
                let res = match op {
                    Op::Add => Some(a.0 + b.0),
                    Op::Sub => Some(a.0 - b.0),
                    Op::Mul => Some(a.0 * b.0),
                    Op::Div if b.0 != 0.0 => Some(a.0 / b.0),
                    Op::Mod if b.0 != 0.0 => Some(a.0 % b.0),
                    _ => None,
                };
                if let Some(v) = res.and_then(OrdNum::new) {
                    return SymbolicVal::Num(v);
                }
            }
            if matches!(lv, SymbolicVal::Opaque) || matches!(rv, SymbolicVal::Opaque) {
                SymbolicVal::Opaque
            } else {
                SymbolicVal::PureExpr(e.render())
            }
        }
        _ => SymbolicVal::Opaque,
    }
}

fn eval_rhs_under_domain(p: &Program, val: &Value, dom: &ClauseDomain) -> SymbolicVal {
    match val {
        Value::Null => SymbolicVal::Null,
        Value::Bool(b) => SymbolicVal::Bool(*b),
        Value::Number(n) => n
            .as_f64()
            .and_then(OrdNum::new)
            .map(SymbolicVal::Num)
            .unwrap_or(SymbolicVal::Opaque),
        Value::String(s) => {
            if let Some(parts) = p.templates.get(s) {
                if let [Part::Expr(expr_text)] = parts.as_slice() {
                    if let Some(expr) = p.expressions.get(expr_text) {
                        return eval_expr_under_domain(expr, dom);
                    }
                    return SymbolicVal::Opaque;
                }
                if parts.iter().all(|part| matches!(part, Part::Literal(_))) {
                    let text_val: String = parts
                        .iter()
                        .filter_map(|part| match part {
                            Part::Literal(t) => Some(t.as_str()),
                            _ => None,
                        })
                        .collect();
                    return SymbolicVal::Str(text_val);
                }
                let mut combined = String::new();
                let mut all_concrete = true;
                let mut any_opaque = false;
                for part in parts {
                    match part {
                        Part::Literal(t) => combined.push_str(t),
                        Part::Expr(expr_text) => {
                            if let Some(expr) = p.expressions.get(expr_text) {
                                let sv = eval_expr_under_domain(expr, dom);
                                if let Some(s_part) = sv.as_str_part() {
                                    combined.push_str(&s_part);
                                } else {
                                    all_concrete = false;
                                    if matches!(sv, SymbolicVal::Opaque) {
                                        any_opaque = true;
                                    }
                                }
                            } else {
                                all_concrete = false;
                                any_opaque = true;
                            }
                        }
                    }
                }
                if all_concrete {
                    SymbolicVal::Str(combined)
                } else if any_opaque {
                    SymbolicVal::Opaque
                } else {
                    SymbolicVal::PureExpr(s.clone())
                }
            } else {
                SymbolicVal::Str(s.clone())
            }
        }
        other => SymbolicVal::Other(other.clone()),
    }
}

fn compare_symbolic_under_domain(
    a: &SymbolicVal,
    b: &SymbolicVal,
    dom: &ClauseDomain,
) -> ValueRelation {
    if a.is_concrete() && b.is_concrete() {
        return if a.eq_concrete(b) {
            ValueRelation::Equivalent
        } else {
            ValueRelation::ProvableConflict
        };
    }
    match (a, b) {
        (SymbolicVal::PureExpr(ea), SymbolicVal::PureExpr(eb)) if ea == eb => {
            ValueRelation::Equivalent
        }
        (SymbolicVal::PureExpr(path), SymbolicVal::Num(n))
        | (SymbolicVal::Num(n), SymbolicVal::PureExpr(path)) => {
            if let Some(nd) = dom.numeric.get(path) {
                if !nd.allows(*n) {
                    return ValueRelation::ProvableConflict;
                }
            }
            ValueRelation::PotentialConflict
        }
        (SymbolicVal::PureExpr(path), SymbolicVal::Str(s))
        | (SymbolicVal::Str(s), SymbolicVal::PureExpr(path)) => {
            if let Some(sd) = dom.scalar.get(path) {
                if !sd.allows(&ScalarVal::Str(s.clone())) {
                    return ValueRelation::ProvableConflict;
                }
            }
            ValueRelation::PotentialConflict
        }
        (SymbolicVal::PureExpr(path), SymbolicVal::Bool(b))
        | (SymbolicVal::Bool(b), SymbolicVal::PureExpr(path)) => {
            if let Some(sd) = dom.scalar.get(path) {
                if !sd.allows(&ScalarVal::Bool(*b)) {
                    return ValueRelation::ProvableConflict;
                }
            }
            ValueRelation::PotentialConflict
        }
        (SymbolicVal::PureExpr(_), _) | (_, SymbolicVal::PureExpr(_)) => {
            if matches!(a, SymbolicVal::Opaque) || matches!(b, SymbolicVal::Opaque) {
                ValueRelation::Unknown
            } else {
                ValueRelation::PotentialConflict
            }
        }
        (SymbolicVal::Opaque, _) | (_, SymbolicVal::Opaque) => ValueRelation::Unknown,
        _ => ValueRelation::Unknown,
    }
}

fn compare_write_values(
    p: &Program,
    val_i: &Value,
    val_j: &Value,
    joint: &Formula,
    stable: bool,
) -> ValueRelation {
    if crate::same_value(val_i, val_j) {
        return ValueRelation::Equivalent;
    }
    let Some(clauses) = to_dnf(joint, false) else {
        return ValueRelation::Unknown;
    };
    let mut saw_sat = false;
    let mut all_equiv = true;
    let mut saw_provable = false;
    let mut saw_potential = false;
    for clause in &clauses {
        let dom = ClauseDomain::from_atoms(p, clause);
        if dom.contradiction {
            continue;
        }
        saw_sat = true;
        let vi = eval_rhs_under_domain(p, val_i, &dom);
        let vj = eval_rhs_under_domain(p, val_j, &dom);
        let rel = compare_symbolic_under_domain(&vi, &vj, &dom);
        match rel {
            ValueRelation::Equivalent => {}
            ValueRelation::ProvableConflict => {
                all_equiv = false;
                if stable && !dom.has_opaque {
                    saw_provable = true;
                } else {
                    saw_potential = true;
                }
            }
            ValueRelation::PotentialConflict => {
                all_equiv = false;
                saw_potential = true;
            }
            ValueRelation::Unknown => {
                all_equiv = false;
            }
        }
    }
    if !saw_sat {
        return ValueRelation::Unknown;
    }
    if all_equiv {
        ValueRelation::Equivalent
    } else if saw_provable {
        ValueRelation::ProvableConflict
    } else if saw_potential {
        ValueRelation::PotentialConflict
    } else {
        ValueRelation::Unknown
    }
}

fn compare_effect_maps_under(
    p: &Program,
    a: &Value,
    b: &Value,
    joint: &Formula,
    stable: bool,
) -> ValueRelation {
    if crate::same_value(a, b) {
        return ValueRelation::Equivalent;
    }
    let (Some(oa), Some(ob)) = (a.as_object(), b.as_object()) else {
        return ValueRelation::ProvableConflict;
    };
    if oa.len() != ob.len() {
        return ValueRelation::ProvableConflict;
    }
    let mut worst = ValueRelation::Equivalent;
    for (k, va) in oa {
        let Some(vb) = ob.get(k) else {
            return ValueRelation::ProvableConflict;
        };
        let rel = if k == "set" || k == "results" {
            compare_effect_maps_under(p, va, vb, joint, stable)
        } else {
            compare_write_values(p, va, vb, joint, stable)
        };
        worst = match (worst, rel) {
            (ValueRelation::ProvableConflict, _) | (_, ValueRelation::ProvableConflict) => {
                ValueRelation::ProvableConflict
            }
            (ValueRelation::PotentialConflict, _) | (_, ValueRelation::PotentialConflict) => {
                ValueRelation::PotentialConflict
            }
            (ValueRelation::Unknown, _) | (_, ValueRelation::Unknown) => ValueRelation::Unknown,
            _ => ValueRelation::Equivalent,
        };
    }
    worst
}

fn rule_var_reads(p: &Program, rule: &Value) -> BTreeSet<String> {
    let mut reads = BTreeSet::new();
    collect_when_vars_reads(p, &rule["when"], &mut reads);
    for (_, value) in pairs(&rule["set"]) {
        collect_template_vars_reads(p, value, &mut reads);
    }
    reads
}

fn collect_expr_vars_reads(expr: &E, out: &mut BTreeSet<String>) {
    let mut stack = vec![expr];
    while let Some(node) = stack.pop() {
        match node {
            E::FieldAccess(parts) if parts.len() >= 2 && parts[0] == "vars" => {
                out.insert(format!("vars.{}", parts[1]));
            }
            E::Binary(l, _, r) => {
                stack.push(l);
                stack.push(r);
            }
            E::Unary(_, inner) => stack.push(inner),
            E::Call(_, args) => stack.extend(args),
            _ => {}
        }
    }
}

fn collect_when_vars_reads(p: &Program, when: &Value, out: &mut BTreeSet<String>) {
    if let Some(s) = when.as_str() {
        if let Some(e) = p.expressions.get(s) {
            collect_expr_vars_reads(e, out);
        }
        return;
    }
    for (_, child) in pairs(when) {
        for item in items(child) {
            collect_when_vars_reads(p, item, out);
        }
    }
}

fn collect_value_vars_reads(p: &Program, v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::String(s) => {
            if let Some(parts) = p.templates.get(s) {
                for part in parts {
                    if let Part::Expr(name) = part {
                        if let Some(e) = p.expressions.get(name) {
                            collect_expr_vars_reads(e, out);
                        }
                    }
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_value_vars_reads(p, item, out);
            }
        }
        Value::Object(map) => {
            for val in map.values() {
                collect_value_vars_reads(p, val, out);
            }
        }
        _ => {}
    }
}

fn collect_template_vars_reads(p: &Program, v: &Value, out: &mut BTreeSet<String>) {
    collect_value_vars_reads(p, v, out);
}

// ---------------------------------------------------------------------------
// Unified Dependency Graph (P0-1)
// ---------------------------------------------------------------------------

pub(crate) struct UnifiedGraph {
    nodes: BTreeMap<String, Value>,
    edges: BTreeMap<(String, String, &'static str), BTreeSet<String>>,
    direct_deps: BTreeMap<String, BTreeSet<String>>,
    direct_dependents: BTreeMap<String, BTreeSet<String>>,
}

impl UnifiedGraph {
    fn bfs(start: &str, adj: &BTreeMap<String, BTreeSet<String>>) -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        let mut queue = VecDeque::from([start.to_owned()]);
        while let Some(cur) = queue.pop_front() {
            if let Some(nexts) = adj.get(&cur) {
                for next in nexts {
                    if next != start && seen.insert(next.clone()) {
                        queue.push_back(next.clone());
                    }
                }
            }
        }
        seen
    }

    pub(crate) fn has_node(&self, id: &str) -> bool {
        self.nodes.contains_key(id)
            || self.direct_deps.contains_key(id)
            || self.direct_dependents.contains_key(id)
    }

    pub(crate) fn keys(&self) -> BTreeSet<String> {
        let mut all: BTreeSet<String> = self.nodes.keys().cloned().collect();
        all.extend(self.direct_deps.keys().cloned());
        all.extend(self.direct_dependents.keys().cloned());
        all
    }

    pub(crate) fn direct_dependencies(&self, id: &str) -> BTreeSet<String> {
        self.direct_deps.get(id).cloned().unwrap_or_default()
    }

    pub(crate) fn direct_dependents(&self, id: &str) -> BTreeSet<String> {
        self.direct_dependents.get(id).cloned().unwrap_or_default()
    }

    pub(crate) fn transitive_dependencies(&self, id: &str) -> BTreeSet<String> {
        Self::bfs(id, &self.direct_deps)
    }

    pub(crate) fn transitive_impact(&self, id: &str) -> BTreeSet<String> {
        Self::bfs(id, &self.direct_dependents)
    }
}

fn resource_source<'a>(p: &'a Program, kind: &str, id: &str) -> &'a str {
    p.origins
        .get(&(kind.to_owned(), id.to_owned()))
        .map(String::as_str)
        .unwrap_or("")
}

fn collect_input_fields(fields: &Value, prefix: &str, out: &mut BTreeMap<String, Value>) {
    for (name, def) in pairs(fields) {
        let key = if prefix.is_empty() {
            format!("facts.{name}")
        } else {
            format!("{prefix}.{name}")
        };
        out.insert(key.clone(), def.clone());
        if def["type"] == "OBJECT" {
            collect_input_fields(&def["fields"], &key, out);
        }
    }
}

#[derive(Debug, Clone)]
struct BoundaryCandidate {
    path: Vec<String>,
    value: Value,
    reason: &'static str,
    origin: &'static str,
}

fn decimal_places(n: f64) -> usize {
    if n.fract() == 0.0 {
        return 0;
    }
    let s = format!("{n:.12}");
    let trimmed = s.trim_end_matches('0');
    trimmed
        .split_once('.')
        .map(|(_, frac)| frac.len().min(12))
        .unwrap_or(0)
}

fn round_to(v: f64, places: usize) -> f64 {
    let scale = 10f64.powi(places as i32);
    let rounded = (v * scale).round() / scale;
    if rounded == 0.0 {
        0.0
    } else {
        rounded
    }
}

fn number_neighbors(raw: &Value, is_int: bool) -> Vec<Value> {
    let mut out = Vec::new();
    if is_int {
        if let Some(n) = raw.as_i64() {
            for delta in [-1i64, 1i64] {
                if let Some(next) = n.checked_add(delta) {
                    if next.unsigned_abs() <= codel_lang::MAX_INT as u64 {
                        out.push(json!(next));
                    }
                }
            }
            return out;
        }
    }
    if let Some(n) = raw.as_f64() {
        if !n.is_finite() || n.abs() > codel_lang::MAX_INT as f64 {
            return out;
        }
        let places = decimal_places(n);
        let step = 10f64.powi(-(places as i32));
        for sign in [-1.0, 1.0] {
            let next = round_to(n + sign * step, places);
            if next.is_finite() && next.abs() <= codel_lang::MAX_INT as f64 {
                if places == 0 && next.fract() == 0.0 {
                    out.push(json!(next as i64));
                } else {
                    out.push(json!(next));
                }
            }
        }
    }
    out
}

fn extract_boundaries_from_expr(
    p: &Program,
    expr: &E,
    origin: &'static str,
    primary: &mut Vec<BoundaryCandidate>,
    threshold_neighbors: &mut Vec<BoundaryCandidate>,
    enum_neighbors: &mut Vec<BoundaryCandidate>,
    in_condition: bool,
) {
    match expr {
        E::Binary(l, Op::And | Op::Or, r) => {
            extract_boundaries_from_expr(
                p,
                l,
                origin,
                primary,
                threshold_neighbors,
                enum_neighbors,
                true,
            );
            extract_boundaries_from_expr(
                p,
                r,
                origin,
                primary,
                threshold_neighbors,
                enum_neighbors,
                true,
            );
        }
        E::Unary(Not, inner) => {
            extract_boundaries_from_expr(
                p,
                inner,
                origin,
                primary,
                threshold_neighbors,
                enum_neighbors,
                true,
            );
        }
        E::Binary(l, op @ (Op::Lt | Op::Le | Op::Gt | Op::Ge | Op::Eq | Op::Ne), r) => {
            let pair = match (l.as_ref(), r.as_ref()) {
                (E::FieldAccess(parts), lit) if parts.len() >= 2 && parts[0] == "facts" => {
                    Some((parts, lit))
                }
                (lit, E::FieldAccess(parts)) if parts.len() >= 2 && parts[0] == "facts" => {
                    Some((parts, lit))
                }
                _ => None,
            };
            if let Some((parts, lit)) = pair {
                let path: Vec<String> = parts[1..].to_vec();
                let full_path = parts.join(".");
                let is_int = is_integer_path(p, &full_path);
                let val_opt = match lit {
                    E::Literal(v) if v.is_number() || v.is_string() || v.is_boolean() => {
                        Some(v.clone())
                    }
                    E::Unary(Negate, inner) => match inner.as_ref() {
                        E::Literal(v) => v
                            .as_i64()
                            .and_then(i64::checked_neg)
                            .map(|i| json!(i))
                            .or_else(|| v.as_f64().filter(|n| n.is_finite()).map(|n| json!(-n))),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(value) = val_opt {
                    let is_threshold = matches!(op, Op::Lt | Op::Le | Op::Gt | Op::Ge);
                    let reason = if is_threshold {
                        "threshold"
                    } else {
                        "equality"
                    };
                    if value.is_number() {
                        for nb in number_neighbors(&value, is_int) {
                            threshold_neighbors.push(BoundaryCandidate {
                                path: path.clone(),
                                value: nb,
                                reason: if is_threshold {
                                    "neighbor_of_threshold"
                                } else {
                                    "neighbor_of_equality"
                                },
                                origin,
                            });
                        }
                    }
                    primary.push(BoundaryCandidate {
                        path,
                        value,
                        reason,
                        origin,
                    });
                }
            }
        }
        E::Binary(l, Op::In | Op::NotIn, r) => {
            if let (E::FieldAccess(parts), E::Literal(Value::Array(arr))) = (l.as_ref(), r.as_ref())
            {
                if parts.len() >= 2 && parts[0] == "facts" {
                    let path: Vec<String> = parts[1..].to_vec();
                    let full_path = parts.join(".");
                    let is_int = is_integer_path(p, &full_path);
                    for item in arr {
                        if item.is_number() || item.is_string() || item.is_boolean() {
                            primary.push(BoundaryCandidate {
                                path: path.clone(),
                                value: item.clone(),
                                reason: "enum_member",
                                origin,
                            });
                            if item.is_number() {
                                for nb in number_neighbors(item, is_int) {
                                    enum_neighbors.push(BoundaryCandidate {
                                        path: path.clone(),
                                        value: nb,
                                        reason: "neighbor_of_enum",
                                        origin,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
        E::FieldAccess(parts) if in_condition && parts.len() >= 2 && parts[0] == "facts" => {
            let full_path = parts.join(".");
            if is_bool_path(p, &full_path) {
                let path: Vec<String> = parts[1..].to_vec();
                for b in [true, false] {
                    primary.push(BoundaryCandidate {
                        path: path.clone(),
                        value: json!(b),
                        reason: "boolean_branch",
                        origin,
                    });
                }
            }
        }
        E::Call(_, args) => {
            for arg in args {
                extract_boundaries_from_expr(
                    p,
                    arg,
                    origin,
                    primary,
                    threshold_neighbors,
                    enum_neighbors,
                    false,
                );
            }
        }
        _ => {}
    }
}

fn collect_when_boundaries(
    p: &Program,
    when: &Value,
    origin: &'static str,
    primary: &mut Vec<BoundaryCandidate>,
    threshold_neighbors: &mut Vec<BoundaryCandidate>,
    enum_neighbors: &mut Vec<BoundaryCandidate>,
) {
    if let Some(s) = when.as_str() {
        if let Some(e) = p.expressions.get(s) {
            extract_boundaries_from_expr(
                p,
                e,
                origin,
                primary,
                threshold_neighbors,
                enum_neighbors,
                true,
            );
        }
        return;
    }
    if let Some(obj) = when.as_object() {
        for key in ["all", "any", "not"] {
            for item in items(&obj.get(key).cloned().unwrap_or(Value::Null)) {
                collect_when_boundaries(
                    p,
                    item,
                    origin,
                    primary,
                    threshold_neighbors,
                    enum_neighbors,
                );
            }
        }
    }
}

fn collect_policy_boundaries(
    p: &Program,
    origin: &'static str,
    primary: &mut Vec<BoundaryCandidate>,
    threshold_neighbors: &mut Vec<BoundaryCandidate>,
    enum_neighbors: &mut Vec<BoundaryCandidate>,
) {
    for row in items(&p.registry) {
        collect_when_boundaries(
            p,
            &row["when"],
            origin,
            primary,
            threshold_neighbors,
            enum_neighbors,
        );
    }
    for (_, pipe) in p.all("pipeline") {
        collect_when_boundaries(
            p,
            &pipe["when"],
            origin,
            primary,
            threshold_neighbors,
            enum_neighbors,
        );
        for row in items(&pipe["decision"]) {
            collect_when_boundaries(
                p,
                &row["when"],
                origin,
                primary,
                threshold_neighbors,
                enum_neighbors,
            );
        }
        for step in items(&pipe["step"]) {
            collect_when_boundaries(
                p,
                &step["when"],
                origin,
                primary,
                threshold_neighbors,
                enum_neighbors,
            );
            for route in items(&step["route"]) {
                collect_when_boundaries(
                    p,
                    &route["when"],
                    origin,
                    primary,
                    threshold_neighbors,
                    enum_neighbors,
                );
            }
        }
    }
    for rows in p.table_rows.values() {
        for row in rows {
            collect_when_boundaries(
                p,
                &row["when"],
                origin,
                primary,
                threshold_neighbors,
                enum_neighbors,
            );
        }
    }
    for (_, rs) in p.all("ruleset") {
        for row in items(&rs["conclusion"]) {
            collect_when_boundaries(
                p,
                &row["when"],
                origin,
                primary,
                threshold_neighbors,
                enum_neighbors,
            );
        }
    }
    for (_, rule) in p.all("rule") {
        collect_when_boundaries(
            p,
            &rule["when"],
            origin,
            primary,
            threshold_neighbors,
            enum_neighbors,
        );
    }
    for (_, feat) in p.all("feature") {
        collect_when_boundaries(
            p,
            &feat["expression"],
            origin,
            primary,
            threshold_neighbors,
            enum_neighbors,
        );
    }
}

fn same_scalar_kind(a: &Value, b: &Value) -> bool {
    (a.is_number() && b.is_number())
        || (a.is_string() && b.is_string())
        || (a.is_boolean() && b.is_boolean())
}

fn canonical_json(v: &Value) -> String {
    match v {
        Value::Object(map) => {
            let mut sorted = BTreeMap::new();
            for (k, val) in map {
                sorted.insert(k, canonical_json(val));
            }
            let inner: Vec<String> = sorted
                .into_iter()
                .map(|(k, val)| format!("{}:{val}", serde_json::to_string(k).unwrap()))
                .collect();
            format!("{{{}}}", inner.join(","))
        }
        Value::Array(arr) => {
            let inner: Vec<String> = arr.iter().map(canonical_json).collect();
            format!("[{}]", inner.join(","))
        }
        _ => v.to_string(),
    }
}

fn replace_nested_field(
    p: &Program,
    seed: &Value,
    path: &[String],
    value: &Value,
) -> Option<Value> {
    if path.is_empty() {
        return None;
    }
    // Validate against schema if INTEGER is required.
    let full = format!("facts.{}", path.join("."));
    if is_integer_path(p, &full) && value.as_f64().is_some_and(|n| n.fract() != 0.0) {
        return None;
    }
    let mut cur = seed;
    for key in path {
        cur = cur.as_object()?.get(key)?;
    }
    if !same_scalar_kind(value, cur) {
        return None;
    }
    if crate::same_value(value, cur) {
        return None;
    }
    fn set_path(node: &Value, path: &[String], value: &Value) -> Value {
        let mut obj = node.as_object().cloned().unwrap();
        if path.len() == 1 {
            obj.insert(path[0].clone(), value.clone());
        } else {
            let next = set_path(&obj[&path[0]], &path[1..], value);
            obj.insert(path[0].clone(), next);
        }
        Value::Object(obj)
    }
    Some(set_path(seed, path, value))
}

impl Policy {
    /// Static analysis of conflicts, redundant rules/rows, and unreachable rules/rows.
    ///
    /// Uses compiled expressions and structured semantics. Distinguishes `provable`
    /// findings from `uncertain` ones (e.g., opaque expressions or exceeding DNF cap).
    pub fn static_analysis(&self) -> Value {
        let p = &self.0;
        let mut conflicts: Vec<Value> = Vec::new();
        let mut redundant: Vec<Value> = Vec::new();
        let mut unreachable: Vec<Value> = Vec::new();
        let mut warnings: Vec<Value> = Vec::new();

        let mut unsat_rules = BTreeSet::new();
        // 1. Per-rule satisfiability check
        for (id, rule) in self.resources("rule") {
            let f = compile_when(p, &rule["when"]);
            if is_unsatisfiable(p, &f) == Tri::True {
                unsat_rules.insert(id.clone());
                let src = resource_source(p, "rule", id);
                let reason = if rule["when"] == "false" {
                    "condition is literal false"
                } else {
                    "condition is provably contradictory"
                };
                unreachable.push(json!({
                    "code": "unreachable_rule",
                    "certainty": "provable",
                    "id": id,
                    "target": format!("rule/{id}"),
                    "location": format!("rule/{id}"),
                    "source": src,
                    "reason": reason
                }));
                warnings.push(json!({
                    "code": "unreachable_rule",
                    "certainty": "provable",
                    "id": id,
                    "source": src,
                    "message": format!("Rule '{id}' is unreachable: {reason}.")
                }));
            }
        }

        // 2. Ruleset-level pairwise checks (conflicts, duplicates, redundancy, VETO shadowing)
        let usage = self.usage_index();
        let mut emitted_conflict_pairs = BTreeSet::new();
        let mut emitted_redundant_pairs = BTreeSet::new();
        let mut emitted_shadowed_rules = BTreeSet::new();

        for (set_id, set) in self.resources("ruleset") {
            let mode = if set["mode"] == "VETO" { "VETO" } else { "ALL" };
            let rule_ids: Vec<&str> = items(&set["rules"]).iter().map(text).collect();
            for i in 0..rule_ids.len() {
                let id_i = rule_ids[i];
                if unsat_rules.contains(id_i) {
                    continue;
                }
                let Some(rule_i) = self.definition("rule", id_i) else {
                    continue;
                };
                let f_i = compile_when(p, &rule_i["when"]);
                let eff_i = rule_effects(rule_i);
                let reads_i = rule_var_reads(p, rule_i);
                let src_i = resource_source(p, "rule", id_i);

                for j in (i + 1)..rule_ids.len() {
                    let id_j = rule_ids[j];
                    if unsat_rules.contains(id_j) {
                        continue;
                    }
                    let Some(rule_j) = self.definition("rule", id_j) else {
                        continue;
                    };
                    let f_j = compile_when(p, &rule_j["when"]);
                    let eff_j = rule_effects(rule_j);
                    let src_j = resource_source(p, "rule", id_j);

                    let overlap = co_satisfiable(p, &f_i, &f_j);
                    if overlap == Tri::False {
                        continue;
                    }
                    let equiv = equivalent(p, &f_i, &f_j);
                    let subsumed = implies(p, &f_j, &f_i);
                    let joint_f = Formula::All(vec![f_i.clone(), f_j.clone()]);
                    let eff_rel = compare_effect_maps_under(p, &eff_i, &eff_j, &f_j, true);

                    if mode == "VETO" && subsumed == Tri::True {
                        if emitted_shadowed_rules.insert((set_id.clone(), id_j.to_owned())) {
                            unreachable.push(json!({
                                "code": "shadowed_rule",
                                "certainty": "provable",
                                "ruleset": set_id,
                                "id": id_j,
                                "target": format!("ruleset/{set_id}/rules/{j}"),
                                "shadowed_by": id_i,
                                "location": format!("ruleset/{set_id}/rules/{j}"),
                                "source": src_j,
                                "reason": format!("in VETO mode, earlier rule '{id_i}' always matches whenever '{id_j}' matches")
                            }));
                            warnings.push(json!({
                                "code": "shadowed_rule",
                                "certainty": "provable",
                                "ruleset": set_id,
                                "id": id_j,
                                "shadowed_by": id_i,
                                "source": src_j,
                                "message": format!("Rule '{id_j}' in VETO ruleset '{set_id}' is shadowed by '{id_i}'.")
                            }));
                        }
                        if eff_rel == ValueRelation::Equivalent
                            && emitted_redundant_pairs.insert((
                                set_id.clone(),
                                id_i.to_owned(),
                                id_j.to_owned(),
                            ))
                        {
                            let code = if equiv == Tri::True {
                                "duplicate_rule"
                            } else {
                                "redundant_rule"
                            };
                            redundant.push(json!({
                                "code": code,
                                "certainty": "provable",
                                "classification": "equivalent",
                                "ruleset": set_id,
                                "rules": [id_i, id_j],
                                "source": src_j,
                                "reason": format!("rule '{id_j}' is covered by earlier rule '{id_i}' with equivalent effects")
                            }));
                        }
                        continue;
                    }

                    // VETO commits at most one matching rule per invocation.
                    if mode == "VETO" {
                        continue;
                    }
                    // In ALL, re-evaluating the same source can add a score, read
                    // updated variables or restore a value overwritten in between.
                    let reads_j = rule_var_reads(p, rule_j);
                    let stable = reads_i.is_empty() && reads_j.is_empty();
                    let overwritten = rule_j["set"].as_object().is_some_and(|writes| {
                        rule_ids[i + 1..j].iter().any(|mid| {
                            self.definition("rule", mid)
                                .and_then(|r| r["set"].as_object())
                                .is_some_and(|set| writes.keys().any(|key| set.contains_key(key)))
                        })
                    });
                    let repeatable = stable && !overwritten && rule_j.get("score").is_none();
                    let eff_rel_stable =
                        compare_effect_maps_under(p, &eff_i, &eff_j, &joint_f, stable);
                    if equiv == Tri::True && eff_rel_stable == ValueRelation::Equivalent {
                        if !repeatable {
                            continue;
                        }
                        if emitted_redundant_pairs.insert((
                            set_id.clone(),
                            id_i.to_owned(),
                            id_j.to_owned(),
                        )) {
                            redundant.push(json!({
                                "code": "duplicate_rule",
                                "certainty": "provable",
                                "classification": "equivalent",
                                "ruleset": set_id,
                                "rules": [id_i, id_j],
                                "source": src_j,
                                "sources": [src_i, src_j],
                                "reason": format!("rules '{id_i}' and '{id_j}' have equivalent conditions and value-equivalent effects")
                            }));
                            warnings.push(json!({
                                "code": "duplicate_rule",
                                "certainty": "provable",
                                "classification": "equivalent",
                                "ruleset": set_id,
                                "rules": [id_i, id_j],
                                "source": src_j,
                                "message": format!("Duplicate rules '{id_i}' and '{id_j}' in ruleset '{set_id}'.")
                            }));
                        }
                        continue;
                    }

                    let mut conflicting_writes: Vec<String> = Vec::new();
                    let mut write_relations: Vec<Value> = Vec::new();
                    let mut worst_rel = ValueRelation::Equivalent;
                    if let (Some(set_i), Some(set_j)) =
                        (rule_i["set"].as_object(), rule_j["set"].as_object())
                    {
                        for (k, val_j) in set_j {
                            if let Some(val_i) = set_i.get(k) {
                                if reads_j.contains(k) {
                                    continue;
                                }
                                let rel = compare_write_values(p, val_i, val_j, &joint_f, stable);
                                if rel != ValueRelation::Equivalent {
                                    conflicting_writes.push(k.clone());
                                    write_relations.push(json!({
                                        "variable": k,
                                        "classification": rel.as_str()
                                    }));
                                    worst_rel = match (worst_rel, rel) {
                                        (ValueRelation::ProvableConflict, _)
                                        | (_, ValueRelation::ProvableConflict) => {
                                            ValueRelation::ProvableConflict
                                        }
                                        (ValueRelation::PotentialConflict, _)
                                        | (_, ValueRelation::PotentialConflict) => {
                                            ValueRelation::PotentialConflict
                                        }
                                        (ValueRelation::Unknown, _)
                                        | (_, ValueRelation::Unknown) => ValueRelation::Unknown,
                                        _ => ValueRelation::Equivalent,
                                    };
                                }
                            }
                        }
                    }

                    if !conflicting_writes.is_empty() {
                        let classification = if worst_rel == ValueRelation::ProvableConflict
                            && stable
                            && overlap == Tri::True
                        {
                            "provable_conflict"
                        } else if worst_rel == ValueRelation::Unknown {
                            "unknown"
                        } else {
                            "potential_conflict"
                        };
                        let certainty = if classification == "provable_conflict" {
                            "provable"
                        } else {
                            "uncertain"
                        };
                        if emitted_conflict_pairs.insert((
                            set_id.clone(),
                            id_i.to_owned(),
                            id_j.to_owned(),
                        )) {
                            let reason = if classification == "provable_conflict"
                                && equiv == Tri::True
                            {
                                format!("rules '{id_i}' and '{id_j}' have equivalent conditions and provably write different values to {}", conflicting_writes.join(", "))
                            } else if classification == "provable_conflict" {
                                format!("rules '{id_i}' and '{id_j}' can match simultaneously and provably write different values to {}", conflicting_writes.join(", "))
                            } else if classification == "unknown" {
                                format!("rules '{id_i}' and '{id_j}' write {} with expressions whose value equality cannot be decided statically (unknown)", conflicting_writes.join(", "))
                            } else {
                                format!("rules '{id_i}' and '{id_j}' may overlap and write potentially different values to {}", conflicting_writes.join(", "))
                            };
                            conflicts.push(json!({
                                "code": "rule_write_conflict",
                                "certainty": certainty,
                                "classification": classification,
                                "ruleset": set_id,
                                "rules": [id_i, id_j],
                                "writes": conflicting_writes,
                                "write_relations": write_relations,
                                "source": src_j,
                                "sources": [src_i, src_j],
                                "reason": reason
                            }));
                            if classification == "provable_conflict" {
                                warnings.push(json!({
                                    "code": "rule_write_conflict",
                                    "certainty": certainty,
                                    "classification": classification,
                                    "ruleset": set_id,
                                    "rules": [id_i, id_j],
                                    "writes": conflicting_writes,
                                    "source": src_j,
                                    "message": format!("Conflicting writes in ruleset '{set_id}' between '{id_i}' and '{id_j}' on {}.", conflicting_writes.join(", "))
                                }));
                            }
                        }
                    } else if stable && equiv == Tri::True {
                        if emitted_conflict_pairs.insert((
                            set_id.clone(),
                            id_i.to_owned(),
                            id_j.to_owned(),
                        )) {
                            conflicts.push(json!({
                                "code": "rule_same_condition",
                                "certainty": "provable",
                                "classification": "potential_conflict",
                                "ruleset": set_id,
                                "rules": [id_i, id_j],
                                "writes": [],
                                "source": src_j,
                                "sources": [src_i, src_j],
                                "reason": format!("rules '{id_i}' and '{id_j}' share equivalent conditions with different effects; check execution order")
                            }));
                            warnings.push(json!({
                                "code": "rule_same_condition",
                                "certainty": "provable",
                                "classification": "potential_conflict",
                                "ruleset": set_id,
                                "rules": [id_i, id_j],
                                "writes": [],
                                "source": src_j,
                                "message": format!("Rules '{id_i}' and '{id_j}' in ruleset '{set_id}' share equivalent conditions; check execution order.")
                            }));
                        }
                    } else if subsumed == Tri::True {
                        let same_writes =
                            match (rule_i["set"].as_object(), rule_j["set"].as_object()) {
                                (Some(si), Some(sj)) => {
                                    !sj.is_empty()
                                        && sj.iter().all(|(k, v)| {
                                            si.get(k).is_some_and(|vi| {
                                                compare_write_values(p, vi, v, &f_j, stable)
                                                    == ValueRelation::Equivalent
                                            })
                                        })
                                }
                                (None, None) => true,
                                _ => false,
                            };
                        if repeatable
                            && same_writes
                            && emitted_redundant_pairs.insert((
                                set_id.clone(),
                                id_i.to_owned(),
                                id_j.to_owned(),
                            ))
                        {
                            redundant.push(json!({
                                    "code": "redundant_rule",
                                    "certainty": "provable",
                                    "classification": "equivalent",
                                    "ruleset": set_id,
                                    "rules": [id_i, id_j],
                                    "source": src_j,
                                    "reason": format!("rule '{id_j}' is subsumed by earlier rule '{id_i}' and adds no new effect")
                                }));
                            warnings.push(json!({
                                    "code": "redundant_rule",
                                    "certainty": "provable",
                                    "classification": "equivalent",
                                    "ruleset": set_id,
                                    "rules": [id_i, id_j],
                                    "source": src_j,
                                    "message": format!("Redundant rule '{id_j}' in ruleset '{set_id}' is subsumed by '{id_i}'.")
                                }));
                        }
                    }
                }
            }
        }

        // 3. First-match row lists (registry, table rows, conclusion, decision, route)
        let mut check_rows = |at: &str,
                              target_prefix: &str,
                              rows: &[Value],
                              impossible: BTreeSet<usize>| {
            let shadowed_legacy: BTreeSet<usize> =
                self.shadowed_thresholds(rows).into_iter().collect();
            let mut prior_formulas: Vec<(usize, Formula, Value)> = Vec::new();
            let mut closed_by: Option<usize> = None;
            let mut seen_exact = BTreeSet::new();
            for (idx, row) in rows.iter().enumerate() {
                let when = &row["when"];
                let formula = compile_when(p, when);
                let eff = row_effects(row);
                let target = if target_prefix.is_empty() {
                    format!("registry/{idx}")
                } else {
                    format!("{target_prefix}/{idx}")
                };
                let mut row_unreachable_reason: Option<(&'static str, Option<usize>, String)> =
                    None;

                if let Some(prev) = closed_by {
                    row_unreachable_reason = Some((
                        "unreachable_row",
                        Some(prev),
                        format!("preceding row {prev} always matches"),
                    ));
                } else if impossible.contains(&idx) {
                    row_unreachable_reason = Some((
                        "impossible_score_range",
                        None,
                        "total_score cannot satisfy this condition given the ruleset score bounds"
                            .into(),
                    ));
                } else if is_unsatisfiable(p, &formula) == Tri::True {
                    row_unreachable_reason = Some((
                        "contradictory_condition",
                        None,
                        if when == "false" {
                            "condition is literal false".into()
                        } else {
                            "condition is provably contradictory".into()
                        },
                    ));
                } else if shadowed_legacy.contains(&idx)
                    || (!when.is_null() && !seen_exact.insert(when.to_string()))
                {
                    let shadow = prior_formulas
                        .iter()
                        .find(|(_, pf, _)| implies(p, &formula, pf) == Tri::True);
                    let shadow_idx = shadow.map(|(pi, _, _)| *pi);
                    if let Some((pi, _, peff)) = shadow {
                        let rel = compare_effect_maps_under(p, peff, &eff, &formula, true);
                        if rel == ValueRelation::Equivalent {
                            redundant.push(json!({
                                "code": "redundant_row",
                                "certainty": "provable",
                                "classification": "equivalent",
                                "at": at,
                                "index": idx,
                                "rows": [pi, idx],
                                "reason": format!("row {idx} is subsumed by row {pi} with equivalent outcome/effect")
                            }));
                        } else {
                            let cls = match rel {
                                ValueRelation::ProvableConflict => "provable_conflict",
                                ValueRelation::PotentialConflict => "potential_conflict",
                                _ => "unknown",
                            };
                            conflicts.push(json!({
                                "code": "row_shadow_conflict",
                                "certainty": if cls == "provable_conflict" { "provable" } else { "uncertain" },
                                "classification": cls,
                                "at": at,
                                "index": idx,
                                "rows": [pi, idx],
                                "reason": format!("row {idx} is shadowed by earlier row {pi} with a different outcome/effect")
                            }));
                        }
                    }
                    row_unreachable_reason = Some((
                        "unreachable_row",
                        shadow_idx,
                        match shadow_idx {
                            Some(pi) => format!("shadowed by earlier row {pi}"),
                            None => "duplicate or shadowed row condition".into(),
                        },
                    ));
                } else if let Some((pi, _, peff)) = prior_formulas
                    .iter()
                    .find(|(_, pf, _)| implies(p, &formula, pf) == Tri::True)
                {
                    row_unreachable_reason = Some((
                        "unreachable_row",
                        Some(*pi),
                        format!("condition is subsumed by earlier row {pi}"),
                    ));
                    let rel = compare_effect_maps_under(p, peff, &eff, &formula, true);
                    if rel == ValueRelation::Equivalent {
                        redundant.push(json!({
                            "code": "redundant_row",
                            "certainty": "provable",
                            "classification": "equivalent",
                            "at": at,
                            "index": idx,
                            "rows": [pi, idx],
                            "reason": format!("row {idx} is subsumed by row {pi} with equivalent outcome/effect")
                        }));
                    } else {
                        let cls = match rel {
                            ValueRelation::ProvableConflict => "provable_conflict",
                            ValueRelation::PotentialConflict => "potential_conflict",
                            _ => "unknown",
                        };
                        conflicts.push(json!({
                            "code": "row_shadow_conflict",
                            "certainty": if cls == "provable_conflict" { "provable" } else { "uncertain" },
                            "classification": cls,
                            "at": at,
                            "index": idx,
                            "rows": [pi, idx],
                            "reason": format!("row {idx} is shadowed by earlier row {pi} with a different outcome/effect")
                        }));
                    }
                }

                if let Some((ucode, shadowed_by, reason)) = row_unreachable_reason {
                    let mut entry = json!({
                        "code": ucode,
                        "certainty": "provable",
                        "at": at,
                        "index": idx,
                        "target": target,
                        "location": format!("{at}/{idx}"),
                        "reason": reason
                    });
                    if let Some(sb) = shadowed_by {
                        entry["shadowed_by"] = json!(sb);
                    }
                    unreachable.push(entry);
                    if ucode == "impossible_score_range" {
                        warnings.push(json!({
                            "code": "impossible_score_range",
                            "at": at,
                            "index": idx
                        }));
                    } else {
                        warnings.push(json!({
                            "code": "unreachable_row",
                            "at": at,
                            "index": idx
                        }));
                    }
                } else if !when.is_null() {
                    if let Some((pi, _, peff)) = prior_formulas
                        .iter()
                        .find(|(_, pf, _)| implies(p, &formula, pf) == Tri::True)
                    {
                        if *peff == eff {
                            redundant.push(json!({
                                "code": "redundant_row",
                                "certainty": "provable",
                                "at": at,
                                "index": idx,
                                "rows": [pi, idx],
                                "reason": format!("row {idx} matches a subset of row {pi} with identical effect")
                            }));
                        }
                    }
                }

                if closed_by.is_none()
                    && (when == "true"
                        || row["default"] == true
                        || (!when.is_null() && formula.is_definitely_true()))
                {
                    closed_by = Some(idx);
                }
                if !when.is_null() {
                    prior_formulas.push((idx, formula, eff));
                }
            }
        };

        check_rows("registry", "", self.registry(), BTreeSet::new());
        for (id, _) in self.resources("table") {
            if let Some(rows) = self.table_rows(id) {
                check_rows(
                    &format!("table/{id}/rows"),
                    &format!("row/{id}"),
                    rows,
                    BTreeSet::new(),
                );
            }
        }
        for (id, set) in self.resources("ruleset") {
            let impossible: BTreeSet<usize> = self.impossible_score_rows(id).into_iter().collect();
            check_rows(
                &format!("ruleset/{id}/conclusion"),
                &format!("row/{id}"),
                items(&set["conclusion"]),
                impossible,
            );
        }
        for (id, pipe) in self.resources("pipeline") {
            check_rows(
                &format!("pipeline/{id}/decision"),
                &format!("row/{id}"),
                items(&pipe["decision"]),
                BTreeSet::new(),
            );
            for step in items(&pipe["step"]) {
                let step_id = text(&step["id"]);
                check_rows(
                    &format!("pipeline/{id}/{step_id}"),
                    &format!("route/{id}/{step_id}"),
                    items(&step["route"]),
                    BTreeSet::new(),
                );
            }
        }

        // 4. Unused rules
        for (id, _) in self.resources("rule") {
            if usage.direct_dependents(&format!("rule.{id}")).is_empty() {
                let src = resource_source(p, "rule", id);
                unreachable.push(json!({
                    "code": "unused_rule",
                    "certainty": "provable",
                    "id": id,
                    "target": format!("rule/{id}"),
                    "location": format!("rule/{id}"),
                    "source": src,
                    "reason": "rule is not referenced by any ruleset or pipeline step"
                }));
                warnings.push(json!({
                    "code": "unused_rule",
                    "id": id
                }));
            }
        }

        // A VETO shadow is local to one call site. Only classify a rule as
        // globally unreachable when every caller shadows it.
        for finding in &mut unreachable {
            if finding["code"] == "shadowed_rule" {
                let id = text(&finding["id"]);
                let callers = usage.direct_dependents(&format!("rule.{id}"));
                if callers.iter().all(|key| {
                    key.strip_prefix("ruleset.").is_some_and(|set| {
                        emitted_shadowed_rules.contains(&(set.to_owned(), id.to_owned()))
                    })
                }) {
                    finding["target"] = json!(format!("rule/{id}"));
                }
            }
        }

        // 5. Include compiler redundant guard warnings in analysis.redundant
        for w in self.warnings() {
            if w["code"] == "W_REDUNDANT_GUARD" {
                redundant.push(json!({
                    "code": "redundant_guard",
                    "certainty": "provable",
                    "source": w["source"],
                    "field": w["field"],
                    "reason": w["message"]
                }));
            }
        }

        // 6. Rule gap detection (II-1) and variable dataflow analysis (II-2)
        let gaps = crate::analysis_extra::detect_rule_gaps(self, &mut warnings);
        let dataflow = crate::analysis_extra::analyze_dataflow(self, &mut warnings);

        let count_certainty = |label: &str| {
            conflicts
                .iter()
                .chain(&redundant)
                .chain(&unreachable)
                .chain(&gaps)
                .filter(|f| f["certainty"] == label)
                .count()
        };
        let provable_conflicts = conflicts
            .iter()
            .filter(|f| f["classification"] == "provable_conflict")
            .count();
        let potential_conflicts = conflicts
            .iter()
            .filter(|f| f["classification"] == "potential_conflict")
            .count();
        let unknown_conflicts = conflicts
            .iter()
            .filter(|f| f["classification"] == "unknown")
            .count();
        let equivalent_count = redundant
            .iter()
            .filter(|f| f["classification"] == "equivalent")
            .count();

        json!({
            "schema_version": 1,
            "conflicts": conflicts,
            "redundant": redundant,
            "unreachable": unreachable,
            "gaps": gaps,
            "dataflow": dataflow,
            "warnings": warnings,
            "summary": {
                "conflicts": conflicts.len(),
                "provable_conflicts": provable_conflicts,
                "potential_conflicts": potential_conflicts,
                "unknown_conflicts": unknown_conflicts,
                "equivalent": equivalent_count,
                "redundant": redundant.len(),
                "unreachable": unreachable.len(),
                "gaps": gaps.len(),
                "dataflow": dataflow["summary"],
                "provable": count_certainty("provable"),
                "uncertain": count_certainty("uncertain")
            }
        })
    }

    /// Build the unified static dependency graph covering resource dependencies,
    /// transitive impact, and `vars.*` read/write data flow across all declarations.
    pub(crate) fn build_dependency_graph(&self) -> UnifiedGraph {
        let p = &self.0;
        let usage = self.usage_index();
        let mut nodes: BTreeMap<String, Value> = BTreeMap::new();
        let mut all_edges: BTreeMap<(String, String, &'static str), BTreeSet<String>> =
            BTreeMap::new();
        let mut direct_deps_map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut direct_dependents_map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

        for owner in usage.keys() {
            if let Some(meta) = usage.node_meta(owner) {
                nodes.insert(owner.to_owned(), meta.clone());
            } else {
                nodes.insert(owner.to_owned(), json!({"resource": owner}));
            }
            for (target, paths) in usage.edges_of(owner) {
                nodes
                    .entry(target.clone())
                    .or_insert_with(|| json!({"resource": target}));
                direct_deps_map
                    .entry(owner.to_owned())
                    .or_default()
                    .insert(target.clone());
                direct_dependents_map
                    .entry(target.clone())
                    .or_default()
                    .insert(owner.to_owned());
                all_edges
                    .entry((owner.to_owned(), target.clone(), "depends_on"))
                    .or_default()
                    .extend(paths.iter().cloned());
            }
        }

        let mut record_var_flow =
            |owner: &str, written: BTreeSet<String>, read: BTreeSet<String>| {
                for var in written {
                    nodes
                        .entry(var.clone())
                        .or_insert_with(|| json!({"resource": var, "kind": "vars"}));
                    direct_dependents_map
                        .entry(owner.to_owned())
                        .or_default()
                        .insert(var.clone());
                    direct_deps_map
                        .entry(var.clone())
                        .or_default()
                        .insert(owner.to_owned());
                    all_edges
                        .entry((owner.to_owned(), var, "writes_var"))
                        .or_default()
                        .insert("/set".into());
                }
                for var in read {
                    nodes
                        .entry(var.clone())
                        .or_insert_with(|| json!({"resource": var, "kind": "vars"}));
                    direct_deps_map
                        .entry(owner.to_owned())
                        .or_default()
                        .insert(var.clone());
                    direct_dependents_map
                        .entry(var.clone())
                        .or_default()
                        .insert(owner.to_owned());
                    all_edges
                        .entry((owner.to_owned(), var, "reads_var"))
                        .or_default()
                        .insert("/when".into());
                }
            };

        for (id, rule) in self.resources("rule") {
            let owner = format!("rule.{id}");
            let mut written = BTreeSet::new();
            let mut read = BTreeSet::new();
            for (k, val) in pairs(&rule["set"]) {
                if let Some(name) = k.strip_prefix("vars.") {
                    written.insert(format!("vars.{name}"));
                }
                collect_template_vars_reads(p, val, &mut read);
            }
            collect_when_vars_reads(p, &rule["when"], &mut read);
            record_var_flow(&owner, written, read);
        }
        for (id, table) in self.resources("table") {
            let owner = format!("table.{id}");
            let mut written = BTreeSet::new();
            let mut read = BTreeSet::new();
            for input in items(&table["inputs"]) {
                if let Some(name) = input.as_str().and_then(|s| s.strip_prefix("vars.")) {
                    let head = name.split_once('.').map_or(name, |(h, _)| h);
                    read.insert(format!("vars.{head}"));
                }
            }
            if let Some(rows) = self.table_rows(id) {
                for row in rows {
                    collect_when_vars_reads(p, &row["when"], &mut read);
                    for (k, val) in pairs(&row["set"]) {
                        if let Some(name) = k.strip_prefix("vars.") {
                            written.insert(format!("vars.{name}"));
                        }
                        collect_template_vars_reads(p, val, &mut read);
                    }
                }
            }
            for (_, val) in pairs(&table["default"]) {
                collect_template_vars_reads(p, val, &mut read);
            }
            record_var_flow(&owner, written, read);
        }
        for (id, rs) in self.resources("ruleset") {
            let owner = format!("ruleset.{id}");
            let mut read = BTreeSet::new();
            for row in items(&rs["conclusion"]) {
                collect_when_vars_reads(p, &row["when"], &mut read);
            }
            record_var_flow(&owner, BTreeSet::new(), read);
        }
        for (id, feat) in self.resources("feature") {
            let owner = format!("feature.{id}");
            let mut read = BTreeSet::new();
            collect_when_vars_reads(p, &feat["expression"], &mut read);
            collect_template_vars_reads(p, &feat["dimension_value"], &mut read);
            collect_value_vars_reads(p, &feat["lookup"]["equals"], &mut read);
            record_var_flow(&owner, BTreeSet::new(), read);
        }
        for (id, pipe) in self.resources("pipeline") {
            let owner = format!("pipeline.{id}");
            let mut written = BTreeSet::new();
            let mut read = BTreeSet::new();
            collect_when_vars_reads(p, &pipe["when"], &mut read);
            for row in items(&pipe["decision"]) {
                collect_when_vars_reads(p, &row["when"], &mut read);
                collect_value_vars_reads(p, &row["results"]["set"], &mut read);
                for act in items(&row["results"]["actions"]) {
                    collect_value_vars_reads(p, &act["params"], &mut read);
                }
            }
            for step in items(&pipe["step"]) {
                collect_when_vars_reads(p, &step["when"], &mut read);
                collect_value_vars_reads(p, &step["params"], &mut read);
                collect_value_vars_reads(p, &step["value"], &mut read);
                if let Some(name) = step["output"]
                    .as_str()
                    .and_then(|s| s.strip_prefix("vars."))
                {
                    let head = name.split_once('.').map_or(name, |(h, _)| h);
                    written.insert(format!("vars.{head}"));
                }
                for r in items(&step["route"]) {
                    collect_when_vars_reads(p, &r["when"], &mut read);
                }
                for member in items(&step["parallel"]) {
                    collect_when_vars_reads(p, &member["when"], &mut read);
                    collect_value_vars_reads(p, &member["params"], &mut read);
                    collect_value_vars_reads(p, &member["value"], &mut read);
                    if let Some(name) = member["output"]
                        .as_str()
                        .and_then(|s| s.strip_prefix("vars."))
                    {
                        let head = name.split_once('.').map_or(name, |(h, _)| h);
                        written.insert(format!("vars.{head}"));
                    }
                }
            }
            record_var_flow(&owner, written, read);
        }
        for (i, row) in self.registry().iter().enumerate() {
            let owner = format!("registry.{i}");
            let mut read = BTreeSet::new();
            collect_when_vars_reads(p, &row["when"], &mut read);
            record_var_flow(&owner, BTreeSet::new(), read);
        }

        UnifiedGraph {
            nodes,
            edges: all_edges,
            direct_deps: direct_deps_map,
            direct_dependents: direct_dependents_map,
        }
    }

    /// Single-resource transitive impact over the unified dependency + `vars.*` graph.
    pub fn impact_of(&self, id: &str) -> Result<Value> {
        let g = self.build_dependency_graph();
        if !g.has_node(id) {
            return Err(err(
                "E_UNRESOLVED_REFERENCE",
                format!("unknown resource {id}"),
            ));
        }
        let usage = self.usage_index();
        let mut node = match usage.describe(id) {
            Ok(mut desc) => {
                desc.as_object_mut().map(|m| m.remove("definition"));
                desc
            }
            Err(_) => json!({
                "resource": id,
                "kind": id.split_once('.').map(|(k, _)| k).unwrap_or("unknown"),
                "dependencies": {},
                "references": g.direct_dependents(id),
                "use_sites": []
            }),
        };
        node["direct_dependencies"] = json!(g.direct_dependencies(id));
        node["direct_dependents"] = json!(g.direct_dependents(id));
        let mut out = self.identity();
        if let Some(revision) = &self.0.catalog_revision {
            out["catalog_revision"] = json!(revision);
        }
        out["analysis"] = json!("static");
        out["live_resources_verified"] = json!(false);
        out["node"] = node;
        out["impact"] = json!(g.transitive_impact(id));
        out["direct_dependents"] = json!(g.direct_dependents(id));
        out["transitive_dependencies"] = json!(g.transitive_dependencies(id));
        Ok(out)
    }

    /// Static dependency graph covering resource dependencies, transitive impact,
    /// and `vars.*` read/write data flow.
    pub fn dependency_graph(&self, filter: Option<&str>) -> Result<Value> {
        let g = self.build_dependency_graph();
        let node_ids = g.keys();

        let selected: BTreeSet<String> = if let Some(focus) = filter {
            if !g.has_node(focus) {
                return Err(err(
                    "E_UNRESOLVED_REFERENCE",
                    format!("unknown resource {focus}"),
                ));
            }
            let mut sub = BTreeSet::from([focus.to_owned()]);
            sub.extend(g.transitive_dependencies(focus));
            sub.extend(g.transitive_impact(focus));
            sub
        } else {
            node_ids
        };

        let mut nodes_out = Vec::new();
        for id in &selected {
            let kind = id.split_once('.').map(|(k, _)| k).unwrap_or("unknown");
            let meta = g.nodes.get(id);
            let direct_deps: Vec<_> = g.direct_dependencies(id).into_iter().collect();
            let direct_dependents: Vec<_> = g.direct_dependents(id).into_iter().collect();
            let trans_deps: Vec<_> = g.transitive_dependencies(id).into_iter().collect();
            let trans_impact: Vec<_> = g.transitive_impact(id).into_iter().collect();
            nodes_out.push(json!({
                "id": id,
                "kind": kind,
                "source": meta.and_then(|m| m.get("source")).cloned().unwrap_or(Value::Null),
                "field": meta.and_then(|m| m.get("field")).cloned().unwrap_or(Value::Null),
                "span": meta.and_then(|m| m.get("span")).cloned().unwrap_or(Value::Null),
                "direct_dependencies": direct_deps,
                "direct_dependents": direct_dependents,
                "transitive_dependencies": trans_deps,
                "transitive_impact": trans_impact
            }));
        }

        let mut edges_out = Vec::new();
        for ((from, to, relation), paths) in g.edges {
            if selected.contains(&from) && selected.contains(&to) {
                edges_out.push(json!({
                    "from": from,
                    "to": to,
                    "relation": relation,
                    "paths": paths
                }));
            }
        }

        Ok(json!({
            "schema_version": 1,
            "revision": self.revision(),
            "analysis": "static",
            "focus": filter,
            "nodes": nodes_out,
            "edges": edges_out,
            "summary": {
                "nodes": nodes_out.len(),
                "edges": edges_out.len()
            }
        }))
    }

    /// Compare baseline (`self`) and candidate policies to report added/removed/modified
    /// resources, changed input schema fields, and direct + transitive impact across both versions
    /// using the unified dependency + `vars.*` graph.
    pub fn change_impact(&self, candidate: &Policy, filter: Option<&str>) -> Result<Value> {
        let old_u = self.usage_index();
        let new_u = candidate.usage_index();
        let old_g = self.build_dependency_graph();
        let new_g = candidate.build_dependency_graph();

        let all_ids: BTreeSet<String> = old_u
            .keys()
            .chain(new_u.keys())
            .map(str::to_owned)
            .collect();
        let mut added = BTreeSet::new();
        let mut removed = BTreeSet::new();
        let mut modified = BTreeSet::new();

        for id in &all_ids {
            let Some((kind, name)) = id.split_once('.') else {
                continue;
            };
            let (before, after) = if kind == "registry" {
                let i = name.parse::<usize>().unwrap();
                (self.registry().get(i), candidate.registry().get(i))
            } else {
                (
                    self.definition(kind, name),
                    candidate.definition(kind, name),
                )
            };
            match (before, after) {
                (None, Some(_)) => {
                    added.insert(id.clone());
                }
                (Some(_), None) => {
                    removed.insert(id.clone());
                }
                (Some(a), Some(b)) if a != b => {
                    modified.insert(id.clone());
                }
                _ => {}
            }
        }

        let mut changed_resources: BTreeSet<String> = BTreeSet::new();
        changed_resources.extend(added.iter().cloned());
        changed_resources.extend(removed.iter().cloned());
        changed_resources.extend(modified.iter().cloned());

        // Compare input schema fields recursively
        let mut old_fields = BTreeMap::new();
        let mut new_fields = BTreeMap::new();
        collect_input_fields(&self.input_contract()["fields"], "", &mut old_fields);
        collect_input_fields(&candidate.input_contract()["fields"], "", &mut new_fields);
        let mut changed_input_fields = BTreeSet::new();
        for key in old_fields.keys().chain(new_fields.keys()) {
            if old_fields.get(key) != new_fields.get(key) {
                changed_input_fields.insert(key.clone());
            }
        }

        let mut all_changed: BTreeSet<String> = changed_resources.clone();
        all_changed.extend(changed_input_fields.iter().cloned());

        // Build merged adjacency across baseline + candidate so cross-version
        // chains (including deleted resources and newly added readers) are preserved.
        let mut merged_dependents: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for g in [&old_g, &new_g] {
            for (k, vs) in &g.direct_dependents {
                merged_dependents
                    .entry(k.clone())
                    .or_default()
                    .extend(vs.iter().cloned());
            }
        }

        let mut per_resource = Vec::new();
        let mut possible_consumers = BTreeSet::new();
        let mut affected_vars = BTreeSet::new();
        let mut affected_rules = BTreeSet::new();
        let mut affected_pipelines = BTreeSet::new();
        let mut affected_rulesets = BTreeSet::new();
        let mut affected_registries = BTreeSet::new();

        for id in &all_changed {
            let old_direct = old_g.direct_dependents(id);
            let new_direct = new_g.direct_dependents(id);
            let old_trans = old_g.transitive_impact(id);
            let new_trans = new_g.transitive_impact(id);
            let mut combined: BTreeSet<String> = BTreeSet::new();
            combined.extend(old_trans.iter().cloned());
            combined.extend(new_trans.iter().cloned());
            combined.extend(UnifiedGraph::bfs(id, &merged_dependents));

            if let Some(target) = filter {
                if id != target && !combined.contains(target) {
                    continue;
                }
            }

            let change_kind = if added.contains(id)
                || (changed_input_fields.contains(id) && !old_fields.contains_key(id))
            {
                "added"
            } else if removed.contains(id)
                || (changed_input_fields.contains(id) && !new_fields.contains_key(id))
            {
                "removed"
            } else {
                "modified"
            };

            let classify = |set: &BTreeSet<String>, self_id: &str| {
                let mut vars = BTreeSet::new();
                let mut rules = BTreeSet::new();
                let mut pipes = BTreeSet::new();
                let mut sets = BTreeSet::new();
                let mut regs = BTreeSet::new();
                for item in set.iter().chain(std::iter::once(&self_id.to_owned())) {
                    if item.starts_with("vars.") {
                        vars.insert(item.clone());
                    } else if item.starts_with("rule.") {
                        rules.insert(item.clone());
                    } else if item.starts_with("pipeline.") {
                        pipes.insert(item.clone());
                    } else if item.starts_with("ruleset.") {
                        sets.insert(item.clone());
                    } else if item.starts_with("registry.") {
                        regs.insert(item.clone());
                    }
                }
                (vars, rules, pipes, sets, regs)
            };
            let (vars, rules, pipes, sets, regs) = classify(&combined, id);
            possible_consumers.extend(combined.iter().cloned());
            affected_vars.extend(vars.iter().cloned());
            affected_rules.extend(rules.iter().cloned());
            affected_pipelines.extend(pipes.iter().cloned());
            affected_rulesets.extend(sets.iter().cloned());
            affected_registries.extend(regs.iter().cloned());

            per_resource.push(json!({
                "id": id,
                "change": change_kind,
                "baseline_direct_dependents": old_direct,
                "candidate_direct_dependents": new_direct,
                "baseline_transitive_impact": old_trans,
                "candidate_transitive_impact": new_trans,
                "combined_impact": combined,
                "affected_vars": vars,
                "affected_rules": rules,
                "affected_pipelines": pipes,
                "affected_rulesets": sets,
                "affected_registries": regs
            }));
        }

        let base_summary = self.static_analysis()["summary"].clone();
        let cand_summary = candidate.static_analysis()["summary"].clone();

        Ok(json!({
            "schema_version": 1,
            "focus": filter,
            "baseline": self.identity(),
            "candidate": candidate.identity(),
            "added_resources": added,
            "removed_resources": removed,
            "modified_resources": modified,
            "changed_resources": changed_resources,
            "changed_input_fields": changed_input_fields,
            "possible_consumers": possible_consumers,
            "affected_vars": affected_vars,
            "affected_rules": affected_rules,
            "affected_pipelines": affected_pipelines,
            "affected_rulesets": affected_rulesets,
            "affected_registries": affected_registries,
            "per_resource": per_resource,
            "compatibility": self.compatibility(candidate),
            "baseline_analysis_summary": base_summary,
            "candidate_analysis_summary": cand_summary
        }))
    }

    /// Generate executable, verified counterexamples for conflicts, constraint violations,
    /// structural gaps, and baseline-vs-candidate behavior changes.
    pub fn generate_counterexamples(
        &self,
        candidate: Option<&Policy>,
        seed: Option<&Value>,
        constraints: Option<&Value>,
        as_of: i64,
        limit: usize,
    ) -> Result<Value> {
        crate::analysis_extra::generate_counterexamples(
            self,
            candidate,
            seed,
            constraints,
            as_of,
            limit,
        )
    }

    /// Generate deduplicated, bounded test cases from compiled expressions over `facts.*`.
    ///
    /// When `candidate` is supplied, its thresholds and enum members are prioritized before
    /// baseline literals. Exact thresholds and enum members precede adjacent neighbor values.
    pub fn generate_boundary_cases(
        &self,
        candidate: Option<&Policy>,
        seed: &Value,
        exclude: &[Value],
        limit: usize,
        include_perturbations: bool,
    ) -> Result<Value> {
        if !seed.is_object() {
            return Err(err("E_INPUT_SCHEMA", "seed request must be a JSON object").stage("cli"));
        }
        let mut seen_requests = BTreeSet::new();
        seen_requests.insert(canonical_json(seed));
        for req in exclude {
            seen_requests.insert(canonical_json(req));
        }

        let mut primary = Vec::new();
        let mut threshold_neighbors = Vec::new();
        let mut enum_neighbors = Vec::new();

        if let Some(cand) = candidate {
            collect_policy_boundaries(
                &cand.0,
                "candidate",
                &mut primary,
                &mut threshold_neighbors,
                &mut enum_neighbors,
            );
        }
        collect_policy_boundaries(
            &self.0,
            "baseline",
            &mut primary,
            &mut threshold_neighbors,
            &mut enum_neighbors,
        );

        let mut cases: Vec<Value> = Vec::new();
        let mut seen_labels = BTreeSet::new();
        let mut truncated = false;
        let schema_policy = candidate.unwrap_or(self);
        let reserve_perturbations = if include_perturbations && limit >= 6 {
            2
        } else if include_perturbations && limit >= 3 {
            1
        } else {
            0
        };
        let boundary_cap = limit.saturating_sub(reserve_perturbations);

        let direct_cap = if boundary_cap > 3 {
            boundary_cap - 2
        } else {
            boundary_cap
        };
        let mut push_boundary = |cases: &mut Vec<Value>,
                                 seen_requests: &mut BTreeSet<String>,
                                 cand: &BoundaryCandidate,
                                 cap: usize|
         -> bool {
            if cases.len() >= cap {
                return false;
            }
            let name = format!("{} = {}", cand.path.join("."), cand.value);
            if seen_labels.contains(&name) {
                return true;
            }
            let Some(request) =
                replace_nested_field(&schema_policy.0, seed, &cand.path, &cand.value)
            else {
                return true;
            };
            let key = canonical_json(&request);
            if !seen_requests.insert(key) {
                return true;
            }
            seen_labels.insert(name.clone());
            cases.push(json!({
                "name": name,
                "kind": "rule_boundary",
                "boundary": true,
                "field": format!("facts.{}", cand.path.join(".")),
                "value": cand.value,
                "reason": cand.reason,
                "origin": cand.origin,
                "request": request
            }));
            true
        };

        // Keep copies of primary boundaries and threshold neighbors for combinatorial pairing.
        let primary_snapshot = primary.clone();
        let threshold_neighbors_snapshot = threshold_neighbors.clone();

        let mut remaining = primary
            .into_iter()
            .chain(threshold_neighbors)
            .chain(enum_neighbors);
        while cases.len() < direct_cap {
            let Some(cand) = remaining.next() else { break };
            push_boundary(&mut cases, &mut seen_requests, &cand, direct_cap);
        }

        // Helper: collect literals across baseline + candidate for DNF solver.
        let mut policy_literals = crate::analysis_extra::collect_policy_literals(&schema_policy.0);
        if candidate.is_some() {
            for (k, vs) in crate::analysis_extra::collect_policy_literals(&self.0) {
                let entry = policy_literals.entry(k).or_default();
                for v in vs {
                    if !entry.contains(&v) {
                        entry.push(v);
                    }
                }
            }
        }

        let diff_fields = |req: &Value| -> (Vec<String>, serde_json::Map<String, Value>) {
            let mut fields = Vec::new();
            let mut values = serde_json::Map::new();
            if let (Some(so), Some(ro)) = (seed.as_object(), req.as_object()) {
                for (k, v) in ro {
                    if so.get(k).is_none_or(|sv| !crate::same_value(sv, v)) {
                        let fk = format!("facts.{k}");
                        fields.push(fk.clone());
                        values.insert(fk, v.clone());
                    }
                }
                for k in so.keys() {
                    if !ro.contains_key(k) {
                        let fk = format!("facts.{k}");
                        fields.push(fk.clone());
                        values.insert(fk, Value::Null);
                    }
                }
            }
            (fields, values)
        };

        let push_request = |cases: &mut Vec<Value>,
                            seen_requests: &mut BTreeSet<String>,
                            req: Value,
                            kind: &str,
                            reason: &str,
                            origin: &str,
                            target: Option<String>,
                            cap: usize|
         -> bool {
            if cases.len() >= cap {
                return false;
            }
            let key = canonical_json(&req);
            if !seen_requests.insert(key) {
                return true;
            }
            let (fields, values) = diff_fields(&req);
            let label = if values.is_empty() {
                kind.to_string()
            } else {
                values
                    .iter()
                    .map(|(k, v)| format!("{}={v}", k.trim_start_matches("facts.")))
                    .collect::<Vec<_>>()
                    .join(" & ")
            };
            let mut item = json!({
                "name": label,
                "kind": kind,
                "boundary": true,
                "fields": fields,
                "values": values,
                "field": if fields.len() == 1 { json!(fields[0]) } else { json!(fields.join("+")) },
                "reason": reason,
                "origin": origin,
                "request": req
            });
            if let Some(t) = target {
                item["target"] = json!(t);
            }
            cases.push(item);
            true
        };

        // Phase II-3b: Coverage-guided reverse generation for still-uncovered branches
        if !truncated && cases.len() < boundary_cap && !schema_policy.needs_resources() {
            let mut trace_reqs: Vec<Value> = vec![seed.clone()];
            trace_reqs.extend(exclude.iter().cloned());
            trace_reqs.extend(cases.iter().map(|c| c["request"].clone()));
            let mut records = Vec::new();
            for req in &trace_reqs {
                let rec = schema_policy.record(req.clone(), 0, &Unbound);
                if rec.result.is_ok() {
                    records.push(rec);
                }
            }
            let traces: Vec<&[Value]> = records.iter().map(|r| r.trace.as_slice()).collect();
            let cov = crate::coverage::report(schema_policy, trace_reqs.len(), &traces);
            let provable: BTreeSet<String> =
                items(&cov["missed_classification"]["provably_unreachable"])
                    .iter()
                    .map(|v| text(v).to_owned())
                    .collect();
            let missed: Vec<String> = items(&cov["missed_classification"]["uncovered_uncertain"])
                .iter()
                .map(|v| text(v).to_owned())
                .filter(|t| !provable.contains(t))
                .collect();
            let p = &schema_policy.0;
            for target in missed {
                if cases.len() >= boundary_cap {
                    truncated = true;
                    break;
                }
                let formula_opt = if let Some(rest) = target.strip_prefix("rule/") {
                    if let Some(id) = rest.strip_suffix("#true") {
                        schema_policy
                            .definition("rule", id)
                            .map(|r| compile_when(p, &r["when"]))
                    } else if let Some(id) = rest.strip_suffix("#false") {
                        schema_policy
                            .definition("rule", id)
                            .map(|r| Formula::Not(Box::new(compile_when(p, &r["when"]))))
                    } else {
                        schema_policy
                            .definition("rule", rest)
                            .map(|r| compile_when(p, &r["when"]))
                    }
                } else if let Some(rest) = target.strip_prefix("row/") {
                    rest.split_once('/').and_then(|(owner, idx_s)| {
                        let idx: usize = idx_s.parse().ok()?;
                        let rows = if let Some(pipe) = schema_policy.definition("pipeline", owner) {
                            items(&pipe["decision"])
                        } else if let Some(rs) = schema_policy.definition("ruleset", owner) {
                            items(&rs["conclusion"])
                        } else {
                            schema_policy.table_rows(owner)?
                        };
                        let row = rows.get(idx)?;
                        let mut parts = Vec::new();
                        for prev in &rows[..idx] {
                            let pf = compile_when(p, &prev["when"]);
                            if !matches!(pf, Formula::False) {
                                parts.push(Formula::Not(Box::new(pf)));
                            }
                        }
                        if row["default"] != true {
                            parts.push(compile_when(p, &row["when"]));
                        }
                        Some(match parts.len() {
                            0 => Formula::True,
                            1 => parts.pop().unwrap(),
                            _ => Formula::All(parts),
                        })
                    })
                } else if let Some(rest) = target.strip_prefix("registry/") {
                    rest.parse::<usize>().ok().and_then(|idx| {
                        let rows = schema_policy.registry();
                        let row = rows.get(idx)?;
                        let mut parts = Vec::new();
                        for prev in &rows[..idx] {
                            parts.push(Formula::Not(Box::new(compile_when(p, &prev["when"]))));
                        }
                        if row["default"] != true {
                            parts.push(compile_when(p, &row["when"]));
                        }
                        Some(Formula::All(parts))
                    })
                } else {
                    None
                };
                if let Some(f) = formula_opt {
                    let solved = crate::analysis_extra::solve_formula_candidates(
                        schema_policy,
                        &f,
                        seed,
                        &policy_literals,
                        2,
                    );
                    for req in solved {
                        let rec = schema_policy.record(req.clone(), 0, &Unbound);
                        if rec.result.is_err() {
                            continue;
                        }
                        let reached = match target.split_once('#') {
                            Some((rule, branch)) => crate::coverage::rule_outcomes(&rec.trace)
                                .iter()
                                .any(|(id, matched)| {
                                    rule.strip_prefix("rule/") == Some(id)
                                        && *matched == (branch == "true")
                                }),
                            None => crate::coverage::path(&rec.trace).contains(&target),
                        };
                        if !reached {
                            continue;
                        }
                        if !push_request(
                            &mut cases,
                            &mut seen_requests,
                            req,
                            "coverage_guided",
                            "uncovered_branch_reverse_solve",
                            if candidate.is_some() {
                                "candidate"
                            } else {
                                "baseline"
                            },
                            Some(target.clone()),
                            boundary_cap,
                        ) {
                            truncated = true;
                            break;
                        }
                    }
                }
            }
        }

        // Phase II-3a: Multi-field combinatorial pairs from primary boundary/enum values
        // AND writer × reader positive/negated conjunctions.
        if !truncated && cases.len() < boundary_cap {
            // Collect distinct primary boundary values per field path.
            let mut by_field: BTreeMap<Vec<String>, Vec<BoundaryCandidate>> = BTreeMap::new();
            for cand in &primary_snapshot {
                let entry = by_field.entry(cand.path.clone()).or_default();
                if !entry
                    .iter()
                    .any(|x| crate::same_value(&x.value, &cand.value))
                {
                    entry.push(cand.clone());
                }
            }
            // Prefer exact threshold / equality / enum values ordered deterministically
            let field_keys: Vec<Vec<String>> = by_field.keys().cloned().collect();
            let mut combo_pairs: Vec<(BoundaryCandidate, BoundaryCandidate)> = Vec::new();
            'pairs: for i in 0..field_keys.len() {
                for j in (i + 1)..field_keys.len() {
                    let list_a = &by_field[&field_keys[i]];
                    let list_b = &by_field[&field_keys[j]];
                    // Prefer exact threshold/equality values and enum members that coincide
                    // with a threshold bound on the same field (boundary-first ordering).
                    let threshold_nums: BTreeSet<i64> = list_b
                        .iter()
                        .chain(
                            threshold_neighbors_snapshot
                                .iter()
                                .filter(|t| t.path == field_keys[j]),
                        )
                        .filter_map(|c| c.value.as_i64())
                        .collect();
                    let mut ordered_b = list_b.clone();
                    ordered_b.sort_by_key(|c| {
                        let is_thresh = matches!(c.reason, "threshold" | "equality");
                        let on_neighbor = c.value.as_i64().is_some_and(|n| {
                            threshold_nums.contains(&(n - 1)) || threshold_nums.contains(&(n + 1))
                        });
                        if is_thresh {
                            0
                        } else if on_neighbor {
                            1
                        } else {
                            2
                        }
                    });
                    for a in list_a.iter().take(4) {
                        for b in ordered_b.iter().take(4) {
                            combo_pairs.push((a.clone(), b.clone()));
                            if combo_pairs.len() >= boundary_cap.saturating_mul(16) {
                                break 'pairs;
                            }
                        }
                    }
                }
            }
            // Emit writer × reader negated/positive combos first if available
            let p = &schema_policy.0;
            let mut var_writers: BTreeMap<String, Vec<Formula>> = BTreeMap::new();
            for (_, rule) in schema_policy.resources("rule") {
                let rf = compile_when(p, &rule["when"]);
                for (k, _) in pairs(&rule["set"]) {
                    if k.starts_with("vars.") {
                        var_writers.entry(k.clone()).or_default().push(rf.clone());
                    }
                }
            }
            for (_, rule) in schema_policy.resources("rule") {
                if cases.len() >= boundary_cap {
                    truncated = true;
                    break;
                }
                let rf = compile_when(p, &rule["when"]);
                let reads = rule_var_reads(p, rule);
                for var in reads {
                    let Some(writers) = var_writers.get(&var) else {
                        continue;
                    };
                    for wf in writers {
                        for combo_f in [
                            Formula::All(vec![wf.clone(), Formula::Not(Box::new(rf.clone()))]),
                            Formula::All(vec![wf.clone(), rf.clone()]),
                        ] {
                            let solved = crate::analysis_extra::solve_formula_candidates(
                                schema_policy,
                                &combo_f,
                                seed,
                                &policy_literals,
                                4,
                            );
                            for req in solved {
                                if diff_fields(&req).0.len() >= 2
                                    && !push_request(
                                        &mut cases,
                                        &mut seen_requests,
                                        req,
                                        "combinatorial",
                                        "multi_field_rule_combination",
                                        if candidate.is_some() {
                                            "candidate"
                                        } else {
                                            "baseline"
                                        },
                                        None,
                                        boundary_cap,
                                    )
                                {
                                    truncated = true;
                                    break;
                                }
                            }
                            if truncated {
                                break;
                            }
                        }
                        if truncated {
                            break;
                        }
                    }
                    if truncated {
                        break;
                    }
                }
            }
            // Emit explicit two-field boundary/enum pairs
            if !truncated {
                for (a, b) in combo_pairs {
                    if let Some(step1) = replace_nested_field(p, seed, &a.path, &a.value) {
                        if let Some(step2) = replace_nested_field(p, &step1, &b.path, &b.value) {
                            if diff_fields(&step2).0.len() >= 2 {
                                let origin = if a.origin == "candidate" || b.origin == "candidate" {
                                    "candidate"
                                } else {
                                    "baseline"
                                };
                                if !push_request(
                                    &mut cases,
                                    &mut seen_requests,
                                    step2,
                                    "combinatorial",
                                    "multi_field_boundary_pair",
                                    origin,
                                    None,
                                    boundary_cap,
                                ) {
                                    truncated = true;
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }

        // Phase II-3c: Missing / null optional field cases
        if !truncated && cases.len() < boundary_cap {
            for (field, req, reason) in
                crate::analysis_extra::extract_missing_or_null_candidates(&schema_policy.0, seed)
            {
                if cases.len() >= boundary_cap {
                    truncated = true;
                    break;
                }
                let key = canonical_json(&req);
                if seen_requests.insert(key) {
                    cases.push(json!({
                        "name": format!("{field} ({reason})"),
                        "kind": "missing_or_null",
                        "boundary": true,
                        "field": field,
                        "fields": [field],
                        "value": Value::Null,
                        "reason": reason,
                        "origin": if candidate.is_some() { "candidate" } else { "baseline" },
                        "request": req
                    }));
                }
            }
        }

        // Fill any remaining space with the deferred literal boundaries.
        for cand in remaining {
            if !push_boundary(&mut cases, &mut seen_requests, &cand, boundary_cap) {
                truncated = true;
                break;
            }
        }

        if include_perturbations && cases.len() < limit {
            if let Some(obj) = seed.as_object() {
                'outer: for (key, val) in obj {
                    let candidates: Vec<Value> = if let Some(i) = val.as_i64() {
                        vec![json!(i - 1), json!(i + 1), json!(0)]
                    } else if let Some(f) = val.as_f64() {
                        vec![json!(f - 1.0), json!(f + 1.0), json!(0.0)]
                    } else if let Some(b) = val.as_bool() {
                        vec![json!(!b)]
                    } else if val.is_string() {
                        vec![json!(""), json!("UNKNOWN")]
                    } else {
                        vec![]
                    };
                    for cand_val in candidates {
                        if crate::same_value(&cand_val, val) {
                            continue;
                        }
                        if cases.len() >= limit {
                            truncated = true;
                            break 'outer;
                        }
                        let mut req = obj.clone();
                        req.insert(key.clone(), cand_val.clone());
                        let req_val = Value::Object(req);
                        if seen_requests.insert(canonical_json(&req_val)) {
                            cases.push(json!({
                                "name": format!("{key} = {cand_val}"),
                                "kind": "perturbation",
                                "boundary": false,
                                "field": format!("facts.{key}"),
                                "value": cand_val,
                                "reason": "generic_perturbation",
                                "origin": "baseline",
                                "request": req_val
                            }));
                        }
                    }
                    if cases.len() >= limit {
                        truncated = true;
                        break;
                    }
                    let mut missing = obj.clone();
                    missing.remove(key);
                    let missing_val = Value::Object(missing);
                    if seen_requests.insert(canonical_json(&missing_val)) {
                        cases.push(json!({
                            "name": format!("{key} 缺失"),
                            "kind": "perturbation",
                            "boundary": false,
                            "field": format!("facts.{key}"),
                            "value": Value::Null,
                            "reason": "missing_field",
                            "origin": "baseline",
                            "request": missing_val
                        }));
                    }
                }
            }
        }

        let mut out = json!({
            "schema_version": 1,
            "revision": self.revision(),
            "limit": limit,
            "truncated": truncated,
            "cases": cases
        });
        if let Some(cand) = candidate {
            out["candidate_revision"] = json!(cand.revision());
        }
        Ok(out)
    }
}
