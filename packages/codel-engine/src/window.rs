//! Civil windows are resolved by the host once, before a provider sees the query.
use super::*;
use jiff::{
    civil::DateTime,
    tz::{Offset, TimeZone},
    Span, Timestamp,
};

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowBounds {
    pub start: i64,
    pub end: i64,
    // Effective UTC offsets at the request and at the two local boundaries.
    // Recording these also reproduces folds/gaps after a host or tzdb change.
    pub offsets: [i32; 3],
}

fn range(_: jiff::Error) -> Error {
    err(
        "E_AS_OF_UNAVAILABLE",
        "window outside supported calendar range",
    )
}

fn subtract(dt: DateTime, unit: WindowUnit, n: i64) -> Result<DateTime> {
    use WindowUnit::*;
    let span = match unit {
        Day => Span::new().try_days(n),
        Week => Span::new().try_weeks(n),
        Month => Span::new().try_months(n),
        Quarter => Span::new().try_months(
            n.checked_mul(3)
                .ok_or_else(|| err("E_INVALID_STRUCTURE", "quarter overflow"))?,
        ),
        Year => Span::new().try_years(n),
        _ => return Err(err("E_INVALID_STRUCTURE", "expected a calendar unit")),
    }
    .map_err(range)?;
    dt.checked_sub(span).map_err(range)
}

fn period_start(dt: DateTime, unit: WindowUnit) -> Result<DateTime> {
    use WindowUnit::*;
    let day = dt.start_of_day();
    match unit {
        Day => Ok(day),
        Week => subtract(day, Day, day.weekday().to_monday_zero_offset().into()),
        Month => Ok(day.first_of_month()),
        Quarter => subtract(day.first_of_month(), Month, ((day.month() - 1) % 3).into()),
        Year => Ok(day.first_of_year()),
        _ => Err(err("E_INVALID_STRUCTURE", "expected a calendar unit")),
    }
}

/// Strict replay is positional. A candidate can skip or reorder reads, so
/// obtain the clock from the same feature and window, never from its ordinal.
/// Only the clock is reused. The normal matcher must still match the whole call.
pub(super) enum WindowHistory<'a> {
    Replay(&'a Record),
    Candidate(BTreeMap<&'a str, Vec<&'a Call>>),
}

impl<'a> FromIterator<&'a Call> for WindowHistory<'a> {
    fn from_iter<T: IntoIterator<Item = &'a Call>>(calls: T) -> Self {
        let mut index = BTreeMap::<&str, Vec<&Call>>::new();
        for call in calls {
            if call.kind == "feature" && call.args.get("window_bounds").is_some() {
                index.entry(&call.id).or_default().push(call);
            }
        }
        Self::Candidate(index)
    }
}

impl WindowHistory<'_> {
    pub(super) fn bounds(
        &self,
        record: &Record,
        id: &str,
        declaration: &V,
        window: Window,
    ) -> Result<WindowBounds> {
        let at = record.as_of;
        let mut saved = None;
        match self {
            Self::Replay(original) => {
                if let Some(obs) = original.observations.get(record.observations.len()) {
                    return WindowBounds::recorded(window, at, &obs.call.args["window_bounds"]);
                }
            }
            Self::Candidate(index) => {
                for call in index.get(id).into_iter().flatten() {
                    if call.as_of != at
                        || call.binding != text(&declaration["from"])
                        || call.declaration["window"] != declaration["window"]
                    {
                        continue;
                    }
                    // A corrupt clock is not evidence. Let exact call matching report
                    // the missing read outside policy fallback handling.
                    let Ok(b) = WindowBounds::recorded(window, at, &call.args["window_bounds"])
                    else {
                        continue;
                    };
                    if saved.replace(b).is_some_and(|other| other != b) {
                        return Err(err(
                            "E_INCOMPARABLE",
                            "conflicting recorded window boundaries",
                        ));
                    }
                }
            }
        }
        saved.map_or_else(|| WindowBounds::resolve(window, at), Ok)
    }
}

enum Clock<'a> {
    Local(&'a TimeZone),
    Recorded([i32; 3]),
}

impl WindowBounds {
    /// Resolve a calendar period or rolling month, quarter or year.
    pub fn resolve(window: Window, as_of: i64) -> Result<Self> {
        Self::calculate(window, as_of, Clock::Local(&TimeZone::system()))
    }

    pub fn recorded(window: Window, as_of: i64, value: &V) -> Result<Self> {
        let mismatch = || err("E_REPLAY", "invalid recorded window boundaries");
        let frozen: Self = serde_json::from_value(value.clone()).map_err(|_| mismatch())?;
        let result = Self::calculate(window, as_of, Clock::Recorded(frozen.offsets))
            .map_err(|_| mismatch())?;
        if result != frozen {
            return Err(mismatch());
        }
        Ok(result)
    }

    fn calculate(window: Window, as_of: i64, clock: Clock<'_>) -> Result<Self> {
        if window.size <= 0 || !window.is_civil() {
            return Err(err("E_INVALID_STRUCTURE", "expected a civil window"));
        }
        let at = Timestamp::from_second(as_of).map_err(range)?;
        let offset = match clock {
            Clock::Recorded(values) => Offset::from_seconds(values[0]).map_err(range)?,
            Clock::Local(zone) => zone.to_offset(at),
        };
        let now = offset.to_datetime(at);
        let (first, until) = match window.include_current {
            None => (subtract(now, window.unit, window.size)?, None),
            Some(include) => {
                let start = period_start(now, window.unit)?;
                (
                    subtract(start, window.unit, window.size - i64::from(include))?,
                    (!include).then_some(start),
                )
            }
        };
        let boundary = |local: DateTime, index: usize| -> Result<(i64, i32)> {
            let utc = match clock {
                Clock::Recorded(values) => Offset::from_seconds(values[index])
                    .map_err(range)?
                    .to_timestamp(local),
                Clock::Local(zone) => zone.to_ambiguous_timestamp(local).compatible(),
            }
            .map_err(range)?
            .as_second();
            let delta = Offset::UTC.to_timestamp(local).map_err(range)?.as_second() - utc;
            Ok((utc, delta as i32))
        };
        let (start, a) = boundary(first, 1)?;
        let (end, b) = match until {
            Some(local) => boundary(local, 2)?,
            None => (as_of, offset.seconds()),
        };
        if start > end || end > as_of {
            return Err(err("E_AS_OF_UNAVAILABLE", "invalid window bounds"));
        }
        Ok(Self {
            start,
            end,
            offsets: [offset.seconds(), a, b],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn unix(s: &str) -> i64 {
        s.parse::<Timestamp>().unwrap().as_second()
    }
    fn check(zone: &str, at: &str, spec: V, start: &str, end: &str) {
        let w = Window::parse(&spec).unwrap();
        let tz = TimeZone::get(zone).unwrap();
        let expected = WindowBounds::calculate(w, unix(at), Clock::Local(&tz)).unwrap();
        assert_eq!(
            (expected.start, expected.end),
            (unix(start), unix(end)),
            "{spec}"
        );
        assert_eq!(
            WindowBounds::recorded(w, unix(at), &json!(expected)).unwrap(),
            expected
        );
    }
    #[test]
    fn calendar_includes_partial_current_and_can_exclude_it() {
        let at = "2026-05-15T14:00:00+08:00";
        for (unit, start) in [
            ("7d", "2026-05-09T00:00:00+08:00"),
            ("1w", "2026-05-11T00:00:00+08:00"),
            ("3mo", "2026-03-01T00:00:00+08:00"),
            ("1q", "2026-04-01T00:00:00+08:00"),
            ("1y", "2026-01-01T00:00:00+08:00"),
        ] {
            check("Asia/Shanghai", at, json!({"calendar":unit}), start, at);
        }
        check(
            "Asia/Shanghai",
            at,
            json!({"calendar":"3mo","include_current":false}),
            "2026-02-01T00:00:00+08:00",
            "2026-05-01T00:00:00+08:00",
        );
        let edge = "2026-05-01T00:00:00+08:00";
        check("Asia/Shanghai", edge, json!({"calendar":"1mo"}), edge, edge);
    }
    #[test]
    fn rolling_month_boundaries_resolve_skipped_and_repeated_local_times() {
        for (at, start) in [
            ("2026-04-08T02:30:00-04:00", "2026-03-08T03:30:00-04:00"),
            ("2026-12-01T01:30:00-05:00", "2026-11-01T01:30:00-04:00"),
        ] {
            check("America/New_York", at, json!("1mo"), start, at);
        }
    }

    #[test]
    fn rolling_months_clamp_once_and_calendar_days_follow_local_time() {
        for (at, unit, start) in [
            ("2024-05-31T16:00:00Z", "1q", "2024-02-29T16:00:00Z"),
            ("2026-05-31T16:00:00Z", "3mo", "2026-02-28T16:00:00Z"),
            ("2024-02-29T16:00:00Z", "1y", "2023-02-28T16:00:00Z"),
            ("2024-03-31T16:00:00Z", "2mo", "2024-01-31T16:00:00Z"),
        ] {
            check("UTC", at, json!(unit), start, at);
        }
        check(
            "America/New_York",
            "2026-03-09T14:00:00-04:00",
            json!({"calendar":"1d","include_current":false}),
            "2026-03-08T00:00:00-05:00",
            "2026-03-09T00:00:00-04:00",
        );
        check(
            "America/New_York",
            "2026-11-02T14:00:00-05:00",
            json!({"calendar":"1d","include_current":false}),
            "2026-11-01T00:00:00-04:00",
            "2026-11-02T00:00:00-05:00",
        );
    }
}
