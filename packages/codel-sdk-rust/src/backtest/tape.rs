//! Positional baseline replay and ambiguity-aware candidate simulation.
use super::{Diagnostic, Evidence, EvidenceRef, Side, Source, Supplement};
use crate::{err, Call, Observation, Policy, Record, Result, Value};

pub(super) fn compare(
    baseline: &Policy,
    candidate: &Policy,
    record: &Record,
    extra: Option<&[Supplement]>,
    candidate_invalid: bool,
    cancelled: &impl Fn() -> bool,
) -> Result<(Side, Side)> {
    let wire = record;
    let resolved = baseline.resolved_record(wire);
    let record = resolved.as_ref();
    let traced = codel_engine::replay_traced(&baseline.0, record, cancelled)?;
    let mut before = Side::complete(traced, (0..record.observations.len()).collect());
    if extra.is_some() {
        before.evidence = Some(Evidence {
            evidence_used: before
                .observations_used
                .iter()
                .copied()
                .map(EvidenceRef::record)
                .collect(),
            ..Evidence::default()
        });
    }
    if candidate_invalid {
        let mut after = Side::invalid_input();
        after.evidence = extra.map(|_| Evidence::default());
        return Ok((before, after));
    }
    if super::same_policy(baseline, candidate, record) {
        return Ok((before.clone(), before));
    }
    super::check(cancelled)?;
    let tape = baseline.comparison_record(candidate, wire, resolved);
    let record = tape.as_ref();
    let mut cursor = Cursor::default();
    let mut missing = None;
    let result = codel_engine::evaluate_tape(
        &candidate.0,
        record,
        extra.into_iter().flatten().map(|s| &s.observation),
        true,
        |calls| {
            super::check(cancelled)?;
            cursor
                .resolve(&record.observations, extra, calls)
                .map_err(|diagnostic| {
                    missing = Some(*diagnostic);
                    err("E_INCOMPARABLE", "unresolved observation")
                })
        },
    );
    let mut after = match result {
        Ok(record) => Side::complete(record, cursor.used),
        Err((e, trace)) => Side::failure(trace, cursor.used, missing.ok_or(*e)?),
    };
    if let Some(entries) = extra {
        let mut evidence = Evidence::default();
        for pick in cursor.order {
            let reference = match pick {
                Pick::Record(i) => EvidenceRef::record(i),
                Pick::Extra(i) => {
                    evidence.supplement_used.push(i);
                    let entry = &entries[i];
                    let classification = entry.classification(baseline, candidate, record);
                    evidence.source_substituted |= classification == "substitution";
                    EvidenceRef {
                        source: match entry.source {
                            Source::Historical => "historical",
                            Source::Mock => "mock",
                            Source::Sample => "sample",
                        },
                        index: i,
                        source_id: Some(entry.source_id.clone()),
                        classification: Some(classification),
                    }
                }
            };
            evidence.evidence_used.push(reference);
        }
        after.evidence = Some(evidence);
    }
    Ok((before, after))
}

impl Policy {
    /// Simulate an observation array with the same ordered group matching as
    /// Record backtests. Missing or ambiguous responses stop before fallback.
    pub fn simulate_strict(
        &self,
        facts: Value,
        as_of: i64,
        limits: crate::ExecutionLimits,
        observations: &[Observation],
        trace: bool,
    ) -> Result<Record> {
        use std::borrow::Cow;
        let mut resolved = Cow::Borrowed(observations);
        for (i, obs) in observations.iter().enumerate() {
            if let Cow::Owned(call) = self.resolve_observation(obs, false) {
                resolved.to_mut()[i].call = call;
            }
        }
        self.simulate_resolved(facts, as_of, limits, &resolved, trace)
    }

    fn simulate_resolved(
        &self,
        facts: Value,
        as_of: i64,
        limits: crate::ExecutionLimits,
        observations: &[Observation],
        trace: bool,
    ) -> Result<Record> {
        let mut cursor = Cursor::default();
        codel_engine::evaluate_event(
            &self.0,
            facts,
            as_of,
            limits,
            observations,
            trace,
            |calls| {
                cursor.resolve(observations, None, calls).map_err(|d| {
                    err(
                        &d.code,
                        format!(
                            "{} {} {} at indices {:?}",
                            d.reason.unwrap_or("missing"),
                            d.kind,
                            d.resource_id,
                            d.candidate_indices
                        ),
                    )
                    .stage("execute")
                })
            },
        )
        .map_err(|(error, _)| *error)
    }

    /// Use the frozen inputs of a Record for a candidate without live calls.
    /// This does not attest to the original decision. Use replay to verify it.
    pub fn simulate_record(&self, record: &Record) -> Result<Record> {
        if record.catalog_revision.is_some() && record.catalog_revision != self.0.catalog_revision {
            return Err(err(
                "E_INCOMPARABLE",
                "record requires its original Catalog",
            ));
        }
        self.simulate_tape(record, &self.resolved_record(record).observations, true)
    }

    pub(crate) fn simulate_tape(
        &self,
        record: &Record,
        observations: &[Observation],
        strict: bool,
    ) -> Result<Record> {
        if let Some(rejection) = record.number_rejection(&self.0, false)? {
            return Ok(rejection);
        }
        let simulate = if strict {
            Self::simulate_resolved
        } else {
            Self::simulate
        };
        let mut next = simulate(
            self,
            record.facts.clone(),
            record.as_of,
            record.limits.clone(),
            observations,
            false,
        )?;
        next.inherit_input_numbers(record);
        Ok(next)
    }

    /// Verify the historical decision positionally before strict simulation.
    pub fn compare_record_strict(&self, candidate: &Policy, record: &Record) -> Result<Record> {
        let verified = self.replay(record)?;
        if candidate.0.catalog_revision != self.0.catalog_revision {
            return Err(err(
                "E_INCOMPARABLE",
                "baseline and candidate require the same Catalog revision",
            ));
        }
        // A verified identical policy has a unique positional alignment, even
        // when repeated calls returned different values.
        if super::same_policy(self, candidate, record) {
            return Ok(verified);
        }
        let tape = self.comparison_record(candidate, record, self.resolved_record(record));
        candidate.simulate_tape(record, &tape.observations, true)
    }
}

enum Pick {
    Record(usize),
    Extra(usize),
}

#[derive(Default)]
pub(super) struct Cursor {
    used: Vec<usize>,
    next_extra: usize,
    order: Vec<Pick>,
}

// Routes are fixed before matching. A consumed, skipped or ambiguous observation
// cannot disappear from the membership check and expose a lower priority reply.
struct Route<'a> {
    call: &'a Call,
    source: Option<Source>,
    last: usize,
}

impl Route<'_> {
    fn lane(&self) -> usize {
        usize::from(self.source.is_some())
    }

    fn matches(&self, i: usize, original: &[Observation], extra: &[Supplement]) -> bool {
        match self.source {
            None => original[i].call == *self.call,
            Some(source) => extra[i].source == source && extra[i].observation.call == *self.call,
        }
    }
}

impl Cursor {
    pub(super) fn resolve(
        &mut self,
        original: &[Observation],
        supplement: Option<&[Supplement]>,
        calls: &[Call],
    ) -> std::result::Result<Vec<Result<Value>>, Box<Diagnostic>> {
        let extra = supplement.unwrap_or_default();
        let mut routes = calls
            .iter()
            .map(|call| {
                let source = if extra.is_empty() || original.iter().any(|o| o.call == *call) {
                    None
                } else if extra
                    .iter()
                    .any(|s| s.source == Source::Historical && s.observation.call == *call)
                {
                    Some(Source::Historical)
                } else {
                    Some(Source::Mock)
                };
                Route {
                    call,
                    source,
                    last: 0,
                }
            })
            .collect::<Vec<_>>();

        let mut next = [self.used.last().map_or(0, |i| i + 1), self.next_extra];
        let lengths = [original.len(), extra.len()];
        let mut end = lengths;
        // The last feasible position leaves room for all later members in
        // that sequence. A forward scan identifies the first missing member.
        for r in routes.iter_mut().rev() {
            let k = r.lane();
            let Some(last) = (next[k]..end[k])
                .rev()
                .find(|&i| r.matches(i, original, extra))
            else {
                for member in &routes {
                    let k = member.lane();
                    let i = (next[k]..lengths[k])
                        .find(|&i| member.matches(i, original, extra))
                        .ok_or_else(|| Diagnostic::missing(member.call, vec![]))?;
                    next[k] = i + 1;
                }
                unreachable!("infeasible sequence must have a gap");
            };
            r.last = last;
            end[k] = last;
        }

        let mut picks = Vec::with_capacity(calls.len());
        let mut replies = Vec::with_capacity(calls.len());
        for r in routes {
            let k = r.lane();
            let indices = (next[k]..=r.last)
                .filter(|&i| r.matches(i, original, extra))
                .collect::<Vec<_>>();
            let first = indices[0];
            let response = |i: usize| {
                if k == 0 {
                    &original[i].response
                } else {
                    &extra[i].observation.response
                }
            };
            let reply = response(first);
            if indices.iter().any(|&i| response(i) != reply) {
                let mut d = Diagnostic::missing(r.call, indices);
                if supplement.is_some() {
                    d.index_source = Some(if k == 0 { "record" } else { "supplement" });
                }
                return Err(Box::new(d));
            }
            if k == 1
                && reply
                    .as_ref()
                    .is_err_and(|e| e.code == "E_AS_OF_UNAVAILABLE")
            {
                let mut d = Diagnostic::missing(r.call, vec![]);
                d.code = "E_AS_OF_UNAVAILABLE".into();
                d.reason = None;
                return Err(Box::new(d));
            }
            next[k] = first + 1;
            if supplement.is_some() {
                picks.push(if k == 0 {
                    Pick::Record(first)
                } else {
                    Pick::Extra(first)
                });
            } else {
                // Preserve legacy P1 prefix reporting on ambiguous groups.
                self.used.push(first);
            }
            replies.push(reply.clone());
        }
        // Only publish P2-A evidence after the entire group succeeds.
        for pick in picks {
            if let Pick::Record(i) = pick {
                self.used.push(i);
            }
            self.order.push(pick);
        }
        self.next_extra = next[1];
        Ok(replies)
    }
}
