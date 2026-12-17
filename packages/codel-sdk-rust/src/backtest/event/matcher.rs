use super::{EventObservation, Matching};
use crate::{backtest::Diagnostic, Call, Result, Value};
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Cursor {
    next: usize,
    snapshots: BTreeSet<usize>,
    pub used: Vec<usize>,
}

impl Cursor {
    // Compute feasibility before ambiguity. All tentative positions stay
    // local until the entire parallel group is safe to resume.
    pub fn resolve(
        &mut self,
        entries: &[EventObservation],
        index: &super::evidence::Positions<'_>,
        calls: &[Call],
    ) -> std::result::Result<Vec<Result<Value>>, Box<Diagnostic>> {
        let mut next = self.next;
        let mut pending = BTreeSet::new();
        let mut matches = Vec::with_capacity(calls.len());
        for call in calls {
            let positions = index
                .get(call)
                .into_iter()
                .flatten()
                .copied()
                .filter(|&i| match entries[i].matching {
                    Matching::Ordered => i >= next,
                    Matching::Snapshot => !self.snapshots.contains(&i) && !pending.contains(&i),
                })
                .collect::<Vec<_>>();
            let first = *positions
                .first()
                .ok_or_else(|| Diagnostic::missing(call, vec![]))?;
            match entries[first].matching {
                Matching::Ordered => next = first + 1,
                Matching::Snapshot => {
                    pending.insert(first);
                }
            }
            matches.push(positions);
        }
        // Only ordered members constrain the last feasible position of a
        // preceding ordered member. Snapshots can be read in either order.
        let mut end = entries.len();
        for indices in matches.iter_mut().rev() {
            if entries[indices[0]].matching == Matching::Ordered {
                indices.truncate(indices.partition_point(|&i| i < end));
                end = *indices.last().expect("forward scan proved feasibility");
            }
        }
        for (call, indices) in calls.iter().zip(&matches) {
            let item = &entries[indices[0]];
            if indices.iter().any(|&i| {
                let other = &entries[i];
                item.observation.response != other.observation.response
                    || (item.matching == Matching::Snapshot
                        && (item.source_id != other.source_id || item.source != other.source))
            }) {
                return Err(Box::new(Diagnostic::missing(call, indices.clone())));
            }
        }
        let mut replies = Vec::with_capacity(calls.len());
        for (call, indices) in calls.iter().zip(&matches) {
            let reply = &entries[indices[0]].observation.response;
            if reply
                .as_ref()
                .is_err_and(|e| e.code == "E_AS_OF_UNAVAILABLE")
            {
                let mut d = Diagnostic::missing(call, vec![]);
                d.code = "E_AS_OF_UNAVAILABLE".into();
                d.reason = None;
                return Err(Box::new(d));
            }
            replies.push(reply.clone());
        }
        self.next = next;
        self.snapshots.extend(pending);
        self.used.extend(matches.iter().map(|v| v[0]));
        Ok(replies)
    }
}
