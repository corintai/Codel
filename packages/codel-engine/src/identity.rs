//! Process-local IDs compatible with the Decision request ID layout.
use codel_lang::{err, Result};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const EPOCH_MS: u64 = 1_704_067_200_000; // 2024-01-01 UTC
const BASE62: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
const MAX_SEQUENCE: u16 = (1 << 12) - 1;

#[derive(Clone, Copy)]
pub enum IdKind {
    Request,
    Execution,
    Delivery,
}

struct Generator {
    pid: u32,
    segment: String,
    node: u64,
    last_ms: Option<u64>,
    sequence: u16,
}

impl Generator {
    fn new(pid: u32) -> Result<Self> {
        let seed =
            getrandom::u64().map_err(|_| err("E_ID_GENERATION", "OS randomness unavailable"))?;
        Ok(Self {
            pid,
            segment: base62::<6>((seed >> 10) % 62u64.pow(6)),
            node: seed & 0x3ff,
            last_ms: None,
            sequence: 0,
        })
    }

    fn next(&mut self, now: u64) -> Result<Option<u64>> {
        if now >= 1 << 41 {
            return Err(err("E_ID_GENERATION", "ID timestamp exhausted"));
        }
        // As in Decision, wait for a newer millisecond if the sequence
        // fills up, including while the clock is catching up after rollback.
        let ms = now.max(self.last_ms.unwrap_or(now));
        if self.last_ms == Some(ms) {
            if self.sequence == MAX_SEQUENCE {
                return Ok(None);
            }
            self.sequence += 1;
        } else {
            self.last_ms = Some(ms);
            self.sequence = 0;
        }
        Ok(Some(
            (ms << 22) | (self.node << 12) | u64::from(self.sequence),
        ))
    }
}

fn base62<const WIDTH: usize>(mut n: u64) -> String {
    let mut digits = [b'0'; WIDTH];
    for digit in digits.iter_mut().rev() {
        *digit = BASE62[(n % 62) as usize];
        n /= 62;
    }
    digits.into_iter().map(char::from).collect()
}

/// Generate a case-sensitive 21-character ID using wall time, independent
/// of policy evaluation time. Cross-process uniqueness is probabilistic.
pub fn generate_id(kind: IdKind) -> Result<String> {
    static STATE: Mutex<Option<Generator>> = Mutex::new(None);
    let prefix = match kind {
        IdKind::Request => "rq",
        IdKind::Execution => "ex",
        IdKind::Delivery => "dl",
    };
    let pid = std::process::id();
    loop {
        let mut state = STATE
            .lock()
            .map_err(|_| err("E_ID_GENERATION", "ID generator unavailable"))?;
        let generator = match state.as_mut() {
            Some(g) if g.pid == pid => g,
            _ => state.insert(Generator::new(pid)?),
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH + Duration::from_millis(EPOCH_MS))
            .map_err(|_| err("E_ID_GENERATION", "clock precedes ID epoch"))?;
        let ms = u64::try_from(now.as_millis())
            .map_err(|_| err("E_ID_GENERATION", "ID timestamp exhausted"))?;
        if let Some(n) = generator.next(ms)? {
            return Ok(format!(
                "{prefix}_{}_{}",
                generator.segment,
                base62::<11>(n)
            ));
        }
        drop(state);
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn process_segment_and_layout_are_shared_across_id_kinds() {
        let request = generate_id(IdKind::Request).unwrap();
        let execution = generate_id(IdKind::Execution).unwrap();
        let delivery = generate_id(IdKind::Delivery).unwrap();
        for (prefix, id) in [("rq_", &request), ("ex_", &execution), ("dl_", &delivery)] {
            assert!(id.starts_with(prefix));
            assert_eq!(id.len(), 21);
            assert_eq!(&id[3..10], &request[3..10]);
            assert_eq!(&id[9..10], "_");
            assert!(id[3..9]
                .bytes()
                .chain(id[10..].bytes())
                .all(|b| b.is_ascii_alphanumeric()));
        }
        assert!(request[10..] < execution[10..] && execution[10..] < delivery[10..]);
    }

    #[test]
    fn rollback_and_exhaustion_never_reuse_an_id() {
        let mut g = Generator::new(1).unwrap();
        g.node = 7;
        let first = (10 << 22) | (7 << 12);
        assert_eq!(g.next(10).unwrap(), Some(first));
        assert_eq!(g.next(9).unwrap(), Some(first + 1));
        for n in 2..=MAX_SEQUENCE {
            assert_eq!(g.next(10).unwrap(), Some(first + u64::from(n)));
        }
        assert_eq!(g.next(10).unwrap(), None);
        assert_eq!(g.next(9).unwrap(), None);
        assert_eq!(g.next(11).unwrap(), Some((11 << 22) | (7 << 12)));
        assert!(g.next(1 << 41).is_err());
    }

    #[test]
    fn concurrent_deliveries_get_distinct_ids() {
        let threads: Vec<_> = (0..8)
            .map(|_| {
                std::thread::spawn(|| {
                    (0..1024)
                        .map(|_| generate_id(IdKind::Delivery).unwrap())
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let ids: HashSet<_> = threads
            .into_iter()
            .flat_map(|t| t.join().unwrap())
            .collect();
        assert_eq!(ids.len(), 8192);
    }
}
