//! Tab-scoped Docker pools. A run always creates fresh local providers and State.
use super::*;
use docker::Pool;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
pub type Progress = tokio::sync::mpsc::Sender<Result<String, std::convert::Infallible>>;
type Slots = BTreeMap<String, Arc<Slot>>;
#[derive(Default)]
pub struct Sessions {
    slots: Mutex<Slots>,
    stopping: AtomicBool,
}
#[derive(Default)]
struct Slot {
    cancel: AtomicBool,
    pool: Mutex<Pool>,
}
const TTL: Duration = Duration::from_secs(600);
fn key(data: &V) -> Result<&str> {
    let Some(v) = data.get("session") else {
        return Ok("");
    };
    let s = v.as_str().context("invalid session")?;
    ensure!(
        s.is_empty()
            || (s.len() == 36
                && s.bytes()
                    .enumerate()
                    .all(|(i, b)| if matches!(i, 8 | 13 | 18 | 23) {
                        b == b'-'
                    } else {
                        b.is_ascii_hexdigit()
                    })),
        "invalid session"
    );
    Ok(s)
}
impl Sessions {
    pub(super) fn execute(
        &self,
        body: &V,
        progress: Option<Progress>,
        task: impl FnOnce(&mut Run) -> Result<V>,
    ) -> Result<V> {
        let id = if progress.is_some() { key(body)? } else { "" };
        let slot = if id.is_empty() {
            Arc::new(Slot::default())
        } else {
            let mut slots = self.slots.lock().unwrap();
            ensure!(slots.len() < 2 || slots.contains_key(id), "session limit");
            slots.entry(id.into()).or_default().clone()
        };
        let mut pool = slot.pool.lock().unwrap();
        let mut run = Run {
            pool: &mut pool,
            progress,
            cancel: &slot.cancel,
            stop: &self.stopping,
            start: Instant::now(),
            stage: "prepare",
        };
        let mut result = run
            .check()
            .and_then(|_| task(&mut run))
            .unwrap_or_else(|err| {
                let mut v = failure(err);
                if run.progress.is_some() {
                    v["problem"] = json!(run.stage)
                }
                v
            });
        if result["problem"] == "engine" {
            result["dockerSetup"] = json!(docker::setup());
        }
        if id.is_empty()
            || result["problem"].is_string()
            || run.check().is_err()
            || run.pool.services.is_empty()
        {
            if let Err(err) = run.close_all() {
                result["problem"] = json!("cleanup");
                result["error"] = json!(err.to_string());
            }
            self.remove(id, &slot);
        } else {
            run.pool.last = Some(Instant::now());
        }
        Ok(result)
    }
    pub fn control(&self, body: &V) -> Result<V> {
        let id = key(body)?;
        ensure!(
            !id.is_empty() && (body["action"] == "status" || body["action"] == "end"),
            "invalid session"
        );
        let empty = json!({"remaining":0,"services":[]});
        let Some(slot) = self.slots.lock().unwrap().get(id).cloned() else {
            return Ok(empty);
        };
        if body["action"] == "end" {
            slot.cancel.store(true, Ordering::Relaxed);
            let mut pool = slot.pool.lock().unwrap();
            let close = pool.close();
            self.remove(id, &slot);
            close?;
            return Ok(empty);
        }
        let Ok(pool) = slot.pool.try_lock() else {
            return Ok(json!({"remaining":TTL.as_secs(),"services":[]}));
        };
        let Some(last) = pool.last else {
            return Ok(empty);
        };
        Ok(
            json!({"remaining":TTL.saturating_sub(last.elapsed()).as_secs(),"services":pool.status()}),
        )
    }
    fn remove(&self, id: &str, slot: &Arc<Slot>) {
        let mut slots = self.slots.lock().unwrap();
        if slots.get(id).is_some_and(|s| Arc::ptr_eq(s, slot)) {
            slots.remove(id);
        }
    }
    pub fn prune(&self, stop: bool) {
        if stop {
            self.stopping.store(true, Ordering::Relaxed);
        }
        let slots = self.slots.lock().unwrap().clone();
        for (id, slot) in slots {
            let mut pool = if stop {
                slot.pool.lock().unwrap()
            } else {
                let Ok(pool) = slot.pool.try_lock() else {
                    continue;
                };
                if pool.last.is_none_or(|t| t.elapsed() < TTL) {
                    continue;
                }
                pool
            };
            slot.cancel.store(true, Ordering::Relaxed);
            self.remove(&id, &slot);
            if let Err(e) = pool.close() {
                eprintln!("Playground: {e}");
            }
        }
    }
}
pub(super) struct Run<'a> {
    pub pool: &'a mut Pool,
    pub stage: &'static str,
    progress: Option<Progress>,
    cancel: &'a AtomicBool,
    stop: &'a AtomicBool,
    start: Instant,
}
impl Run<'_> {
    pub fn check(&self) -> Result<()> {
        ensure!(
            !self.cancel.load(Ordering::Relaxed)
                && !self.stop.load(Ordering::Relaxed)
                && !self.progress.as_ref().is_some_and(Progress::is_closed),
            "session cancelled"
        );
        ensure!(
            self.start.elapsed() < Duration::from_secs(600),
            "simulation timed out"
        );
        Ok(())
    }
    // Intermediate byte counts are superseded by the next sample. A slow
    // browser must not stall the engine's download stream.
    pub fn sample(&self, msg: V) {
        if let Some(tx) = &self.progress {
            let _ = tx.try_send(Ok(format!("{msg}\n")));
        }
    }
    pub fn emit(&self, msg: V) {
        if let Some(tx) = &self.progress {
            let _ = tx.blocking_send(Ok(format!("{msg}\n")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn end_cancels_running_job_and_waits_for_it_to_release_the_pool() {
        let sessions = Sessions::default();
        let body = json!({"session":"00000000-0000-0000-0000-000000000001","action":"end"});
        let (tx, _rx) = tokio::sync::mpsc::channel(8);
        let (ready, started) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            let job = s.spawn(|| {
                sessions.execute(&body, Some(tx), |run| {
                    ready.send(()).unwrap();
                    let start = Instant::now();
                    while run.check().is_ok() && start.elapsed() < Duration::from_secs(3) {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    run.check()?;
                    anyhow::bail!("job was not cancelled")
                })
            });
            started.recv_timeout(Duration::from_secs(3)).unwrap();
            assert_eq!(sessions.control(&body).unwrap()["services"], json!([]));
            assert!(sessions.slots.lock().unwrap().is_empty());
            assert_eq!(job.join().unwrap().unwrap()["error"], "session cancelled");
        });
    }
}
