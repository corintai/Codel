//! Request-local physical reads. No lazy member is evaluated in advance.
//! Each logical call still binds its own SQL and decodes the result separately.
use super::*;

const MAX_SCANS: usize = 4;
const MAX_SAMPLES: usize = 4096;
const MAX_KEY_BYTES: usize = 8192;
const MAX_SNAPSHOT_BYTES: usize = 65536;

#[derive(Default)]
pub struct EvaluationScans(Mutex<Vec<Entry>>);

struct Entry {
    source: Arc<()>,
    key: String,
    data: Arc<Scan>,
}
pub(super) enum Scan {
    Values(Vec<V>),
    Snapshot(Rows),
}

pub(super) struct Slot<'a> {
    store: &'a EvaluationScans,
    source: &'a Arc<()>,
    key: String,
}

impl EvaluationScans {
    pub fn clear(&self) {
        if let Ok(mut entries) = self.0.lock() {
            entries.clear();
        }
    }

    pub(super) fn slot<'a>(
        &'a self,
        source: &'a Source,
        c: &Call,
        sql: &str,
        values: &[V],
    ) -> Option<Slot<'a>> {
        let logical = c.declaration["from"].as_str()?;
        if sql.len() > MAX_KEY_BYTES
            || logical.len() > MAX_KEY_BYTES
            || values.len() > MAX_KEY_BYTES
            || values
                .iter()
                .map(|v| v.as_str().map_or(1, str::len))
                .sum::<usize>()
                > MAX_KEY_BYTES
        {
            return None;
        }
        // The bound query fixes the projection, predicates, scope and window.
        // Include the actual Source instance so credentials cannot cross.
        let key = serde_json::to_string(&(logical, c.as_of, sql, values)).ok()?;
        (key.len() <= MAX_KEY_BYTES).then_some(Slot {
            store: self,
            source: &source.identity,
            key,
        })
    }
}

impl Slot<'_> {
    pub(super) fn read(&self, trace: Option<&QueryTrace>) -> Option<Arc<Scan>> {
        let entries = self.store.0.lock().ok()?;
        let entry = entries
            .iter()
            .find(|s| Arc::ptr_eq(&s.source, self.source) && s.key == self.key)?;
        if let Some(trace) = trace {
            trace
                .reused
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        Some(entry.data.clone())
    }

    fn insert(self, data: Scan) {
        if let Ok(mut entries) = self.store.0.lock() {
            if entries.len() < MAX_SCANS {
                entries.push(Entry {
                    source: self.source.clone(),
                    key: self.key,
                    data: Arc::new(data),
                });
            }
        }
    }

    pub(super) fn snapshot(self, rows: &Rows) {
        // Bound raw SQL cells before decoding any JSON arrays.
        if rows.len() <= 2
            && rows
                .iter()
                .flatten()
                .all(|v| v.is_string() || v.is_number() || v.is_boolean() || v.is_null())
            && rows
                .iter()
                .flatten()
                .filter_map(V::as_str)
                .map(str::len)
                .sum::<usize>()
                <= MAX_SNAPSHOT_BYTES
        {
            self.insert(Scan::Snapshot(rows.clone()));
        }
    }
}

impl Source {
    pub(super) async fn reduce(
        &self,
        sql: &str,
        values: Vec<V>,
        mut reducer: codel_engine::NumericAggregate<'_>,
        slot: Option<Slot<'_>>,
        reused: Option<Arc<Scan>>,
    ) -> Result<V> {
        if let Some(data) = reused {
            let Scan::Values(rows) = data.as_ref() else {
                return Err(invalid());
            };
            for v in rows {
                reducer.push(v)?;
            }
            return reducer.finish();
        }
        let mut pending = slot.map(|s| (s, Vec::new()));
        let mut flag = 0;
        let mut numeric = Ok(());
        self.query_each(sql, values, |row| {
            flag = flag.max(row.get(1).and_then(V::as_u64).ok_or_else(invalid)?);
            if flag != 0 || numeric.is_err() {
                return Ok(());
            }
            let n = row.first().ok_or_else(invalid)?;
            numeric = reducer.push(n);
            if let Some((_, saved)) = &mut pending {
                if saved.len() < MAX_SAMPLES {
                    saved.push(n.clone());
                } else {
                    // Oversized scans remain streaming; never replay a prefix.
                    pending = None;
                }
            }
            Ok(())
        })
        .await?;
        sql::check_flag(flag)?;
        numeric?;
        let result = reducer.finish()?;
        if let Some((s, saved)) = pending {
            s.insert(Scan::Values(saved));
        }
        Ok(result)
    }
}
