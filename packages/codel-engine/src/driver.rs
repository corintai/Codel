//! Deferred execution suspends only at a host call or a parallel group.
use super::*;
use std::{
    future::{poll_fn, Future},
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
};

#[derive(Default)]
pub(super) struct Exchange {
    request: Option<Call>,
    siblings: std::collections::VecDeque<Call>,
    replies: Vec<Result<V>>,
}
pub(super) enum Driver<'a> {
    Inline(&'a dyn Provider),
    Deferred(&'a Mutex<Exchange>),
}
impl Driver<'_> {
    pub(super) async fn invoke(&self, call: &Call) -> Result<V> {
        match self {
            Self::Inline(provider) => provider.call(call),
            Self::Deferred(_) => self
                .parallel(std::slice::from_ref(call))
                .await
                .pop()
                .unwrap(),
        }
    }
    pub(super) async fn parallel(&self, calls: &[Call]) -> Vec<Result<V>> {
        match self {
            Self::Inline(provider) => provider.parallel(calls),
            Self::Deferred(slot) => {
                {
                    let mut x = slot.lock().unwrap();
                    x.request = Some(calls[0].clone());
                    x.siblings.extend(calls[1..].iter().cloned());
                }
                poll_fn(|_| {
                    let mut x = slot.lock().unwrap();
                    if x.replies.len() == calls.len() {
                        Poll::Ready(std::mem::take(&mut x.replies))
                    } else {
                        Poll::Pending
                    }
                })
                .await
            }
        }
    }
}
pub(super) fn complete<F: Future>(task: F) -> F::Output {
    match std::pin::pin!(task).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(output) => output,
        Poll::Pending => unreachable!("inline execution never suspends"),
    }
}
/// Completion includes the decision or diagnostic, plus any recorded observations.
pub enum Progress {
    Pending(Call, Continuation),
    Complete(Record),
}
/// A single-use continuation. Drop to cancel. An issued commit cannot be undone.
pub struct Continuation {
    task: Pin<Box<dyn Future<Output = Record> + Send>>,
    exchange: Arc<Mutex<Exchange>>,
}
impl Continuation {
    pub fn resume(self, answer: Result<V>) -> Progress {
        let sibling = {
            let mut x = self.exchange.lock().unwrap();
            x.replies.push(answer);
            x.siblings.pop_front()
        };
        match sibling {
            Some(call) => Progress::Pending(call, self),
            None => self.advance(),
        }
    }
    /// Additional independent GETs ready alongside the pending call.
    pub fn siblings(&self) -> Vec<Call> {
        self.exchange
            .lock()
            .unwrap()
            .siblings
            .iter()
            .cloned()
            .collect()
    }
    /// Resume the pending call and its siblings together in declaration order.
    pub fn resume_batch(self, replies: Vec<Result<V>>) -> Result<Progress> {
        {
            let mut x = self.exchange.lock().unwrap();
            if replies.len() != x.siblings.len() + 1 {
                return Err(err("E_SDK", "wrong number of provider replies"));
            }
            x.siblings.clear();
            x.replies.extend(replies);
        }
        Ok(self.advance())
    }
    fn advance(mut self) -> Progress {
        match self
            .task
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            Poll::Ready(record) => Progress::Complete(record),
            Poll::Pending => {
                let call = self
                    .exchange
                    .lock()
                    .unwrap()
                    .request
                    .take()
                    .expect("pending provider call");
                Progress::Pending(call, self)
            }
        }
    }
}
pub fn start(
    p: Arc<Program>,
    facts: V,
    as_of: i64,
    limits: ExecutionLimits,
    record: bool,
) -> Progress {
    let exchange = Arc::new(Mutex::new(Exchange::default()));
    let slot = exchange.clone();
    let task = Box::pin(async move {
        run_policy(
            &p,
            Driver::Deferred(&slot),
            facts,
            as_of,
            limits,
            record,
            record,
            None,
        )
        .await
    });
    Continuation { task, exchange }.advance()
}

/// Drive the same suspended evaluator as `start` from a closed tape. An
/// outer error stops *before* resumption, preserving the trace prefix and
/// preventing policy fallback. Inner errors are real recorded replies.
pub fn evaluate_tape<'a>(
    p: &Program,
    input: &'a Record,
    extra: impl IntoIterator<Item = &'a Observation>,
    trace: bool,
    answer: impl FnMut(&[Call]) -> Result<Vec<Result<V>>>,
) -> std::result::Result<Record, (Box<Error>, Vec<V>)> {
    if let Some(record) = input
        .number_rejection(p, trace)
        .map_err(|e| (Box::new(e), vec![]))?
    {
        return Ok(record);
    }
    evaluate_event(
        p,
        input.facts.clone(),
        input.as_of,
        input.limits.clone(),
        input.observations.iter().chain(extra),
        trace,
        answer,
    )
    .map(|mut record| {
        record.inherit_input_numbers(input);
        record
    })
}

/// Evaluate one independent request with a frozen clock and budget. The
/// callback resolves an entire pending group before the policy resumes.
pub fn evaluate_event<'a>(
    p: &Program,
    facts: V,
    as_of: i64,
    limits: ExecutionLimits,
    observations: impl IntoIterator<Item = &'a Observation>,
    trace: bool,
    answer: impl FnMut(&[Call]) -> Result<Vec<Result<V>>>,
) -> std::result::Result<Record, (Box<Error>, Vec<V>)> {
    let windows = observations.into_iter().map(|o| &o.call).collect();
    evaluate_frozen(p, facts, as_of, limits, trace, windows, answer)
}

pub(super) fn evaluate_frozen(
    p: &Program,
    facts: V,
    as_of: i64,
    limits: ExecutionLimits,
    trace: bool,
    windows: window::WindowHistory<'_>,
    mut answer: impl FnMut(&[Call]) -> Result<Vec<Result<V>>>,
) -> std::result::Result<Record, (Box<Error>, Vec<V>)> {
    let slot = Mutex::new(Exchange::default());
    let mut run = new_run(
        p,
        Driver::Deferred(&slot),
        facts,
        as_of,
        limits,
        true,
        trace,
        None,
    );
    if let window::WindowHistory::Replay(record) = &windows {
        run.replay_types = Some(&record.action_types);
    }
    run.windows = windows;
    let result = {
        let mut task = std::pin::pin!(run.decision(None));
        let mut cx = Context::from_waker(Waker::noop());
        loop {
            if let Poll::Ready(result) = task.as_mut().poll(&mut cx) {
                break Ok(result);
            }
            let mut x = slot.lock().unwrap();
            let calls: Vec<_> = x
                .request
                .take()
                .into_iter()
                .chain(x.siblings.drain(..))
                .collect();
            match answer(&calls) {
                Ok(replies) if replies.len() == calls.len() => x.replies = replies,
                Ok(_) => break Err(err("E_SDK", "wrong number of tape replies")),
                Err(error) => break Err(error),
            }
        }
    };
    match result {
        Ok(decision) => Ok(run.finish(decision)),
        Err(error) => Err((Box::new(error), run.record.trace)),
    }
}
