use super::{Comparison, Plan, RunSummary, Side, Status, SCHEMA_VERSION};
use crate::{coverage, Policy, Value};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

type Counts = BTreeMap<String, usize>;

#[derive(Default)]
struct Distribution {
    ok: usize,
    error: usize,
    missing: usize,
    blocked: usize,
    outcomes: Counts,
    visits: Counts,
    matches: Counts,
}

fn count_once(counts: &mut Counts, ids: &[String]) {
    for key in ids.iter().collect::<BTreeSet<_>>() {
        *counts.entry(key.clone()).or_default() += 1;
    }
}

impl Distribution {
    fn add(&mut self, side: &Side) {
        match side.status {
            Status::Ok => {
                self.ok += 1;
                *self.outcomes.entry(outcome(side).into()).or_default() += 1;
                count_once(&mut self.visits, &side.path);
                count_once(&mut self.matches, &side.hits);
            }
            Status::Error => self.error += 1,
            Status::Missing => self.missing += 1,
            Status::Blocked => self.blocked += 1,
        }
    }

    fn summary(&self) -> Value {
        json!({"ok":self.ok,"error":self.error,"missing":self.missing,"blocked":self.blocked,"outcomes":self.outcomes})
    }

    fn coverage(&self, policy: &Policy) -> Value {
        let mut result = json!({});
        for (kind, targets) in coverage::targets(policy) {
            let mut requests = Counts::new();
            let mut matched = Counts::new();
            let mut missed = Vec::new();
            for target in targets {
                let n = self.visits.get(&target).copied().unwrap_or_default();
                if n == 0 {
                    missed.push(target.clone());
                }
                if let Some(rule) = target.strip_prefix("rule/") {
                    matched.insert(
                        target.clone(),
                        self.matches.get(rule).copied().unwrap_or_default(),
                    );
                }
                requests.insert(target, n);
            }
            result[kind] = json!({"total":requests.len(),"covered":requests.len()-missed.len(),
                "missed":missed, "requests":requests});
            if kind == "rules" {
                result[kind]["matched"] = json!(matched);
            }
        }
        result
    }
}

fn outcome(side: &Side) -> &str {
    side.decision.as_ref().expect("successful decision")["outcome"]
        .as_str()
        .expect("engine outcome")
}

#[derive(Default, serde::Serialize)]
struct Usage {
    total: usize,
    comparable: usize,
    incomparable: usize,
    changed: usize,
    source_substituted: usize,
}

#[derive(Default)]
pub(super) struct Stats {
    usage: Option<[Usage; 3]>,
    baseline: Distribution,
    candidate: Distribution,
    pairs: BTreeMap<(String, String), usize>,
    changed: usize,
    numeric_type_only: usize,
    destinations_changed: usize,
    path_changed: usize,
    hits_changed: usize,
    observations_changed: usize,
    fields_changed: Counts,
    output_fields_changed: Counts,
    pub(super) writes_changed: usize,
    pub(super) source_substituted: usize,
    error: usize,
    missing: usize,
    blocked: usize,
}

impl Stats {
    /// Count exclusions once per input, including pairs where both sides failed.
    fn excluded(&self) -> usize {
        self.error + self.missing + self.blocked
    }

    pub(super) fn add(&mut self, row: &Comparison) {
        if let Some(e) = &row.candidate.evidence {
            let group = if e.evidence_used.iter().any(|r| r.source == "mock") {
                2
            } else {
                usize::from(!e.supplement_used.is_empty())
            };
            let counts = &mut self.usage.get_or_insert_with(Default::default)[group];
            counts.total += 1;
            counts.source_substituted += usize::from(e.source_substituted);
            if let Some(diff) = &row.diff {
                counts.comparable += 1;
                counts.changed += usize::from(diff.changed);
                self.source_substituted += usize::from(e.source_substituted);
            } else {
                counts.incomparable += 1;
            }
        }
        self.add_pair(&row.baseline, &row.candidate, row.status, row.diff.as_ref());
    }

    pub(super) fn add_pair(
        &mut self,
        baseline: &Side,
        candidate: &Side,
        status: &str,
        diff: Option<&super::Diff>,
    ) {
        self.baseline.add(baseline);
        self.candidate.add(candidate);
        if let Some(diff) = diff {
            self.changed += usize::from(diff.changed);
            // Preserve the structural comparison and the original stored values.
            // Classify its numeric-only subset separately for the summary.
            if diff.changed
                && !diff.outcome_changed
                && baseline
                    .decision
                    .as_ref()
                    .zip(candidate.decision.as_ref())
                    .is_some_and(|(a, b)| crate::same_value(a, b))
            {
                self.numeric_type_only += 1;
            }
            self.destinations_changed += usize::from(diff.destinations_changed);
            self.path_changed += usize::from(diff.path_changed);
            self.hits_changed += usize::from(diff.hits_changed);
            self.observations_changed += usize::from(diff.observations_changed);
            for &name in &diff.fields {
                *self.fields_changed.entry(name.to_owned()).or_default() += 1;
            }
            for name in &diff.output_fields {
                *self.output_fields_changed.entry(name.clone()).or_default() += 1;
            }
            let pair = (outcome(baseline).into(), outcome(candidate).into());
            *self.pairs.entry(pair).or_default() += 1;
        } else if status == "error" {
            self.error += 1;
        } else if status == "blocked" {
            self.blocked += 1;
        } else {
            self.missing += 1;
        }
    }

    pub(super) fn add_single(&mut self, candidate: &Side) {
        self.candidate.add(candidate);
    }

    pub(super) fn finish_single(self, policy: &Policy, total: usize) -> RunSummary {
        let candidate = self.candidate;
        RunSummary {
            summary: json!({"schema_version":SCHEMA_VERSION,"total":total,
                "denominator":candidate.ok,"excluded":total-candidate.ok,
                "fields_changed":null,"output_fields_changed":null,"path_changed":null,
                "hits_changed":null,"observations_changed":null,
                "error":candidate.error,"missing":candidate.missing,"blocked":candidate.blocked,
                "candidate":candidate.summary(),"comparable":null,"incomparable":null,
                "changed":null,"unchanged":null,"destinations_changed":null,"outcome_changed":null,"compatibility":null}),
            transitions: json!({"schema_version":SCHEMA_VERSION,"pairs":[],"before":{},"after":{}}),
            coverage: json!({"schema_version":SCHEMA_VERSION,"candidate":candidate.coverage(policy)}),
        }
    }

    pub(super) fn finish(self, plan: Plan<'_>, total: usize) -> RunSummary {
        let incomparable = self.excluded();
        let mut before = Counts::new();
        let mut after = Counts::new();
        let mut pairs = Vec::new();
        let mut comparable = 0;
        let mut outcome_changed = 0;
        for ((from, to), count) in self.pairs {
            comparable += count;
            if from != to {
                outcome_changed += count;
            }
            pairs.push(json!({"from":from,"to":to,"count":count}));
            *before.entry(from).or_default() += count;
            *after.entry(to).or_default() += count;
        }
        let mut reports = RunSummary {
            summary: json!({"schema_version":SCHEMA_VERSION,"total":total,"comparable":comparable,
                "incomparable":incomparable,"error":self.error,"missing":self.missing,"blocked":self.blocked,
                "changed":self.changed,"unchanged":comparable-self.changed,"outcome_changed":outcome_changed,
                "denominator":comparable,"excluded":incomparable,
                "fields_changed":self.fields_changed,"output_fields_changed":self.output_fields_changed,
                "path_changed":self.path_changed,"hits_changed":self.hits_changed,
                "observations_changed":self.observations_changed,
                "destinations_changed":self.destinations_changed,
                "baseline":self.baseline.summary(),"candidate":self.candidate.summary(),
                "compatibility":plan.baseline.compatibility(plan.candidate)}),
            transitions: json!({"schema_version":SCHEMA_VERSION,"pairs":pairs,"before":before,"after":after}),
            coverage: json!({"schema_version":SCHEMA_VERSION, "baseline":self.baseline.coverage(plan.baseline),
                "candidate":self.candidate.coverage(plan.candidate)}),
        };
        if self.numeric_type_only != 0 {
            reports.summary["numeric_type_only"] = json!(self.numeric_type_only);
            reports.summary["value_changed"] = json!(self.changed - self.numeric_type_only);
        }
        if let Some([none, historical, mock]) = self.usage {
            reports.summary["source_substituted"] = json!(self.source_substituted);
            reports.summary["supplement_usage"] =
                json!({"none":none, "historical":historical, "mock":mock});
        }
        reports
    }
}
