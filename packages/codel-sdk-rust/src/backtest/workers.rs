use super::{check, stats::Stats, tape, Comparison, Plan, Row, RunSummary, SupplementedRow};
use crate::{err, Result};
use std::{sync::mpsc, thread};

#[derive(Clone, Copy, Debug)]
pub struct SupplementOptions {
    pub allow_mock: bool,
    /// Also bounds the number of admitted but unpublished rows.
    pub workers: usize,
}

impl Default for SupplementOptions {
    fn default() -> Self {
        Self {
            allow_mock: false,
            workers: 1,
        }
    }
}

/// As with run, callers preflight the entire stream (IDs, provenance and
/// ordering) and publish only on success. Workers never access the input
/// iterator or sink. Each worker has at most one outstanding request.
pub fn run_supplemented(
    plan: Plan<'_>,
    options: SupplementOptions,
    rows: impl IntoIterator<Item = Result<impl Into<super::CheckedRow<SupplementedRow>>>>,
    mut sink: impl FnMut(&Comparison) -> Result<()>,
    mut progress: impl FnMut(usize),
    cancelled: impl Fn() -> bool + Sync,
) -> Result<RunSummary> {
    let evaluate = |index, checked: super::CheckedRow<SupplementedRow>| {
        let mut input = checked.row;
        check(&cancelled)?;
        let Row { id, record } = input.row;
        for item in &mut input.observations {
            item.validate_for_plan(plan, record.as_of, options.allow_mock)?;
            if let std::borrow::Cow::Owned(call) =
                plan.candidate.resolve_observation(&item.observation, false)
            {
                item.observation.call = call;
            }
        }
        let (before, after) = tape::compare(
            plan.baseline,
            plan.candidate,
            &record,
            Some(&input.observations),
            checked.candidate_invalid,
            &cancelled,
        )?;
        Ok(Comparison::new(
            plan,
            index,
            id,
            record.as_of,
            before,
            after,
        ))
    };
    let mut stats = Stats::default();
    let count = ordered(
        options.workers,
        rows.into_iter().map(|r| r.map(Into::into)),
        evaluate,
        |row| {
            sink(row)?;
            stats.add(row);
            progress(row.index + 1);
            Ok(())
        },
        &cancelled,
    )?;
    Ok(stats.finish(plan, count))
}

/// Keep the iterator, sink and reductions on the caller's thread. Each
/// worker owns a single outstanding slot, drained in admission order.
pub(super) fn ordered<I: Send, O: Send>(
    workers: usize,
    rows: impl IntoIterator<Item = Result<I>>,
    evaluate: impl Fn(usize, I) -> Result<O> + Sync,
    mut sink: impl FnMut(&O) -> Result<()>,
    cancelled: &impl Fn() -> bool,
) -> Result<usize> {
    if !(1..=64).contains(&workers) {
        return Err(err("E_USAGE", "workers must be between 1 and 64").stage("arguments"));
    }
    let mut count = 0;
    let failure = || err("E_SDK", "backtest worker unavailable").stage("evaluate");
    thread::scope(|scope| -> Result<()> {
        let mut pool = Vec::new();
        let mut rows = rows.into_iter().fuse().enumerate();
        let mut admitted = 0;
        loop {
            check(cancelled)?;
            if admitted - count < workers {
                if let Some((index, input)) = rows.next() {
                    let input = input?;
                    if pool.len() < workers {
                        let (send, work) = mpsc::sync_channel(1);
                        let (done, recv) = mpsc::sync_channel::<Result<O>>(1);
                        let evaluate = &evaluate;
                        thread::Builder::new()
                            .spawn_scoped(scope, move || {
                                for (index, input) in work {
                                    if done.send(evaluate(index, input)).is_err() {
                                        break;
                                    }
                                }
                            })
                            .map_err(|_| failure())?;
                        pool.push((send, recv));
                    }
                    pool[index % workers]
                        .0
                        .send((index, input))
                        .map_err(|_| failure())?;
                    admitted += 1;
                    continue;
                }
            }
            if count == admitted {
                break;
            }
            let row = pool[count % workers].1.recv().map_err(|_| failure())??;
            check(cancelled)?;
            sink(&row)?;
            count += 1;
        }
        Ok(())
    })?;
    if count == 0 {
        return Err(err("E_DATASET", "empty backtest").stage("validate"));
    }
    Ok(count)
}
