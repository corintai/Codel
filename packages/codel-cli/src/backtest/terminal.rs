//! Format the aggregated report after publication, without rereading any rows.
use super::{output::Format, sqlite, Options};
use codel::{backtest::RunSummary, Value};
use codel_lang::pairs;
use std::{collections::BTreeSet, time::Duration};

fn count(value: &Value) -> u64 {
    value.as_u64().unwrap_or_default()
}

fn number(n: u64) -> String {
    let mut s = n.to_string();
    for i in (1..s.len()).rev().skip(2).step_by(3) {
        s.insert(i, ',');
    }
    s
}

fn change(before: u64, after: u64) -> String {
    match after.cmp(&before) {
        std::cmp::Ordering::Equal => "0".into(),
        std::cmp::Ordering::Greater => format!("+{}", number(after - before)),
        std::cmp::Ordering::Less => format!("-{}", number(before - after)),
    }
}

pub(super) fn label(text: &str) -> String {
    let mut safe = String::new();
    for ch in text.chars() {
        if matches!(ch, '\\' | '\'' | '"') {
            safe.push(ch);
        } else {
            safe.extend(ch.escape_debug());
        }
    }
    safe
}

pub(super) fn render(report: &RunSummary, options: &Options, elapsed: Duration) -> String {
    let s = &report.summary;
    let paired = s["comparable"].is_number();
    let title = if paired {
        "Policy comparison"
    } else if options.save_baseline {
        "Baseline saved"
    } else {
        "Backtest completed"
    };
    let n = |key: &str| number(count(&s[key]));
    let mut lines = vec![format!(
        "\n{title}  |  {} samples  |  {:.2} s",
        n("total"),
        elapsed.as_secs_f64()
    )];
    let denominator = count(&s["denominator"]);
    lines.push(format!(
        "{} {}  |  {} excluded ({} missing, {} errors, {} blocked)",
        number(denominator),
        if paired { "comparable" } else { "successful" },
        n("excluded"),
        n("missing"),
        n("error"),
        n("blocked")
    ));
    if denominator == 0 {
        lines.push(
            if paired {
                "No comparable samples."
            } else {
                "No successful samples."
            }
            .into(),
        );
    } else if paired {
        lines.push(format!(
            "{} results changed  |  {} outcomes changed  |  {} unchanged",
            n("changed"),
            n("outcome_changed"),
            n("unchanged")
        ));
        if count(&s["numeric_type_only"]) > 0 {
            lines.push(format!(
                "Of the changed results  |  {} value changes  |  {} numeric type only",
                n("value_changed"),
                n("numeric_type_only")
            ));
        }
        if s["writes_changed"].is_number() {
            lines.push(format!(
                "Samples with changed State writes  {}",
                n("writes_changed")
            ));
        }
        comparison(&mut lines, &report.transitions, denominator);
        let fields: Vec<_> = pairs(&s["output_fields_changed"])
            .map(|(key, value)| format!("{} ({})", label(key), number(count(value))))
            .collect();
        if !fields.is_empty() {
            lines.push(format!("Output fields changed  {}", fields.join(", ")));
        }
    } else {
        lines.push(format!(
            "\n{:<18} {:>12} {:>10}",
            "Outcome", "Count", "Share"
        ));
        for (name, value) in pairs(&s["candidate"]["outcomes"]) {
            let v = count(value);
            lines.push(format!(
                "{:<18} {:>12} {:>9.2}%",
                label(name),
                number(v),
                100.0 * v as f64 / denominator as f64
            ));
        }
    }
    let file = match options.output_format {
        Format::Sqlite => sqlite::NAME,
        Format::Jsonl => "summary.json",
    };
    lines.push(format!(
        "\nReport  {}",
        label(&options.output.join(file).to_string_lossy())
    ));
    lines.join("\n")
}

fn comparison(lines: &mut Vec<String>, transitions: &Value, denominator: u64) {
    // A successful side can have an excluded partner. Only the transition
    // marginals cover the same set of samples on both sides.
    let before = &transitions["before"];
    let after = &transitions["after"];
    let names: BTreeSet<_> = pairs(before).chain(pairs(after)).map(|(k, _)| k).collect();
    let width = names
        .iter()
        .map(|k| label(k).len())
        .max()
        .unwrap_or(0)
        .max(12);
    lines.push(format!(
        "\n{:<width$} {:>12} {:>12} {:>12} {:>13}",
        "Outcome", "Baseline", "Candidate", "Change", "Share (pp)"
    ));
    for name in names {
        let a = count(&before[name]);
        let b = count(&after[name]);
        let share = |x| 100.0 * x as f64 / denominator as f64;
        let delta = share(b) - share(a);
        lines.push(format!(
            "{:<width$} {:>12} {:>12} {:>12} {delta:>+13.2}",
            label(name),
            number(a),
            number(b),
            change(a, b)
        ));
    }
    let rate = |side: &Value| 100.0 * count(&side["APPROVE"]) as f64 / denominator as f64;
    if before.get("APPROVE").is_some() || after.get("APPROVE").is_some() {
        lines.push(format!(
            "\nApproval rate  {:.2}% -> {:.2}%",
            rate(before),
            rate(after)
        ));
    }
    for pair in codel_lang::items(&transitions["pairs"]) {
        if pair["from"] != pair["to"] {
            lines.push(format!(
                "{} -> {}  {}",
                label(codel_lang::text(&pair["from"])),
                label(codel_lang::text(&pair["to"])),
                number(count(&pair["count"]))
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn paths_keep_separators_and_quotes_but_escape_control_characters() {
        assert_eq!(
            super::label("C:\\Alice's data\\out\n"),
            r"C:\Alice's data\out\n"
        );
        assert!(!super::label("out\u{1b}[0m").contains('\u{1b}'));
    }
}
