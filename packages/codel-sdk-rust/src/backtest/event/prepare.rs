use super::{evidence::invalid, input, EventObservation, EventPlan, EventRow, Matching};
use crate::{backtest::FrozenReply, err, Call, Observation, Result, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// A position identifies one frozen invocation within this request across
/// both sides. Ordered positions follow source chronology and may be sparse.
pub struct EventReply {
    pub position: usize,
    pub matching: Matching,
    pub reply: FrozenReply,
}

/// Discover logical requests against frozen inputs. The resolver receives
/// the exact Call and its zero-based occurrence within the current side.
/// Return None for unknown evidence, including unprovable visibility.
/// Equal positions across policies must identify identical evidence.
pub fn prepare_event_observations(
    plan: &EventPlan<'_>,
    facts: &Value,
    as_of: i64,
    mut resolve: impl FnMut(&Call, usize) -> Result<Option<EventReply>>,
) -> Result<Vec<EventObservation>> {
    if !facts.is_object() {
        return Err(invalid());
    }
    let mut combined = BTreeMap::new();
    let mut prefixes = Vec::new();
    let policies = [plan.baseline, Some(plan.candidate)];
    for (side, policy) in policies.into_iter().enumerate() {
        let Some(policy) = policy else { continue };
        let (request, _) = input(policy, facts, plan.input_mode);
        let mut used = BTreeSet::new();
        let mut issued = HashMap::new();
        let mut verified = Vec::new();
        let mut last = None;
        let mut gap = false;
        let run = codel_engine::evaluate_event(
            &policy.0,
            request,
            as_of,
            plan.limits.clone(),
            [],
            false,
            |calls| {
                let mut responses = Vec::new();
                for call in calls {
                    let occurrence = issued.entry(call.clone()).or_insert(0);
                    let frozen = policy.frozen_call(call);
                    let Some(EventReply {
                        position,
                        matching,
                        reply,
                    }) = resolve(&frozen, *occurrence)?
                    else {
                        gap = true;
                        break;
                    };
                    let mut item = EventObservation {
                        source: reply.source,
                        source_id: reply.source_id,
                        available_at: reply.available_at,
                        matching,
                        observation: Observation {
                            call: frozen,
                            response: reply.response,
                        },
                    };
                    let keys = item.validate(plan, as_of)?;
                    if keys[side].as_deref() != Some(call) {
                        return Err(invalid());
                    }
                    // Store the unambiguous projected form when an unbound and
                    // bound policy resolve the same frozen source position.
                    if let Some(field) = super::super::supplement::projection_field(call) {
                        let projected = policies.into_iter().zip(keys).find_map(|(owner, key)| {
                            let key = key?;
                            let decl = owner?.runtime_declaration(&key).unwrap_or(&key.declaration);
                            decl.get(field).map(|_| decl.clone())
                        });
                        if let Some(key) = projected {
                            item.observation.call.declaration = key;
                        }
                    }
                    if combined
                        .get(&position)
                        .is_some_and(|previous| previous != &item)
                    {
                        return Err(invalid());
                    }
                    let entry = combined.entry(position).or_insert(item);
                    if !used.insert(position)
                        || (matching == Matching::Ordered && last.is_some_and(|i| position <= i))
                        || entry
                            .observation
                            .response
                            .as_ref()
                            .is_err_and(|e| e.code == "E_AS_OF_UNAVAILABLE")
                    {
                        gap = true;
                        break;
                    }
                    if matching == Matching::Ordered {
                        last = Some(position);
                    }
                    *occurrence += 1;
                    verified.push(position);
                    responses.push(entry.observation.response.clone());
                }
                if gap {
                    verified.truncate(verified.len() - responses.len());
                    Err(err("E_INCOMPARABLE", "unresolved event call"))
                } else {
                    Ok(responses)
                }
            },
        );
        if let Err((error, _)) = run {
            if !gap {
                return Err(*error);
            }
        }
        prefixes.push(verified);
    }
    let positions: Vec<_> = combined.keys().copied().collect();
    let row = EventRow {
        id: "preparation".into(),
        as_of,
        facts: facts.clone(),
        observations: combined.into_values().collect(),
    };
    let indexes = row.index(plan)?;
    let active = &indexes[2 - prefixes.len()..];
    // Recheck the merged sequence with the same atomic matcher used during
    // comparison. Never let divergent branches supply unverified replies.
    // Ambiguity can shorten the verified prefix. A new or substituted
    // invocation would silently use evidence from the other policy.
    for ((policy, verified), index) in plan.policies().zip(prefixes).zip(active) {
        let (side, _) = super::evaluate_side(
            plan,
            (policy, false, &row.facts),
            &row,
            (index, None),
            &|| false,
            0,
            None,
        )?;
        for (i, &offset) in side.result.observations_used.iter().enumerate() {
            if verified.get(i) != Some(&positions[offset]) {
                return Err(invalid());
            }
        }
    }
    Ok(row.observations)
}
