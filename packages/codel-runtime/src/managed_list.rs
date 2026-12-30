//! A host-maintained versioned list. Administrative calls stay outside the DSL.
use super::*;
use std::sync::RwLock;

struct Entry {
    value: V,
    start: i64,
    end: Option<i64>,
}
impl Entry {
    fn visible(&self, at: i64) -> bool {
        self.start <= at && self.end.is_none_or(|end| at < end)
    }
}
#[derive(Default)]
pub struct ManagedList(RwLock<Vec<Entry>>);
impl ManagedList {
    /// Append a membership interval. Overlapping intervals for a key are rejected.
    pub fn add(&self, value: V, start: i64, end: Option<i64>) -> Result<()> {
        if end.is_some_and(|e| e <= start) {
            return Err(invalid());
        }
        let mut rows = self.0.write().map_err(|_| invalid())?;
        let key = StaticList::new(vec![value.clone()])?;
        for row in rows.iter() {
            if key.matches("EXACT", &row.value)?
                && row.end.is_none_or(|e| e > start)
                && end.is_none_or(|e| e > row.start)
            {
                return Err(invalid());
            }
        }
        rows.push(Entry { value, start, end });
        Ok(())
    }
    pub fn remove(&self, value: &V, at: i64) -> Result<bool> {
        let mut rows = self.0.write().map_err(|_| invalid())?;
        let key = StaticList::new(vec![value.clone()])?;
        for (idx, row) in rows.iter_mut().enumerate() {
            if row.visible(at) && key.matches("EXACT", &row.value)? {
                if at == row.start {
                    rows.remove(idx);
                } else {
                    row.end = Some(at);
                }
                return Ok(true);
            }
        }
        Ok(false)
    }
    pub fn get_all(&self, at: i64) -> Result<Vec<V>> {
        Ok(self
            .0
            .read()
            .map_err(|_| invalid())?
            .iter()
            .filter(|r| r.visible(at))
            .map(|r| r.value.clone())
            .collect())
    }
}
impl Provider for ManagedList {
    fn call(&self, c: &Call) -> Result<V> {
        if c.kind != "list" {
            return Err(invalid());
        }
        StaticList::new(self.get_all(c.as_of)?)?
            .matches(local::mode(&c.declaration), &c.args)
            .map(V::Bool)
    }
}
