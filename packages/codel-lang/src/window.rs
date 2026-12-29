use super::{err, json, Error, Result, V};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WindowUnit {
    Second,
    Minute,
    Hour,
    Day,
    Week,
    Month,
    Quarter,
    Year,
}

use WindowUnit::*;
const UNITS: [(WindowUnit, &str, &str); 8] = [
    (Second, "s", "SECOND"),
    (Minute, "min", "MINUTE"),
    (Hour, "h", "HOUR"),
    (Day, "d", "DAY"),
    (Week, "w", "WEEK"),
    (Month, "mo", "MONTH"),
    (Quarter, "q", "QUARTER"),
    (Year, "y", "YEAR"),
];

/// None selects a rolling window. Some(true) counts the current calendar period.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Window {
    pub size: i64,
    pub unit: WindowUnit,
    pub include_current: Option<bool>,
}

fn invalid() -> Error {
    err("E_INVALID_STRUCTURE", "invalid window: use a positive size and s, min, h, d, w, mo, q or y; calendar windows start at DAY")
}

impl Window {
    pub fn parse(value: &V) -> Result<Self> {
        let calendar = value.get("calendar").is_some() || value["type"] == "CALENDAR";
        let (size, unit) =
            if let Some(short) = value.as_str().or_else(|| value["calendar"].as_str()) {
                if !value.is_string()
                    && value.as_object().is_none_or(|o| {
                        o.keys()
                            .any(|k| !matches!(k.as_str(), "calendar" | "include_current"))
                    })
                {
                    return Err(invalid());
                }
                let (n, suffix) = short.split_at(
                    short
                        .find(|c: char| !c.is_ascii_digit())
                        .ok_or_else(invalid)?,
                );
                if n.starts_with('0') {
                    return Err(invalid());
                }
                (
                    n.parse::<i64>().map_err(|_| invalid())?,
                    UNITS.iter().find(|u| u.1 == suffix).ok_or_else(invalid)?.0,
                )
            } else {
                let fields = value.as_object().ok_or_else(invalid)?;
                if fields
                    .keys()
                    .any(|k| !matches!(k.as_str(), "type" | "size" | "unit" | "include_current"))
                    || fields
                        .get("type")
                        .is_some_and(|ty| ty != "ROLLING" && ty != "CALENDAR")
                {
                    return Err(invalid());
                }
                (
                    value["size"].as_i64().ok_or_else(invalid)?,
                    UNITS
                        .iter()
                        .find(|u| value["unit"] == u.2)
                        .ok_or_else(invalid)?
                        .0,
                )
            };
        let include_current = match value.get("include_current") {
            Some(V::Bool(b)) if calendar => Some(*b),
            Some(_) => return Err(invalid()),
            None => calendar.then_some(true),
        };
        let window = Self {
            size,
            unit,
            include_current,
        };
        // Match the maximum spans representable by the calendar library.
        if size <= 0
            || (calendar && matches!(unit, Second | Minute | Hour))
            || (window.is_civil()
                && size
                    > match unit {
                        Day => 7_304_484,
                        Week => 1_043_497,
                        Month => 239_976,
                        Quarter => 79_992,
                        Year => 19_998,
                        _ => 0,
                    })
            || (!window.is_civil() && window.seconds().is_none())
        {
            return Err(invalid());
        }
        Ok(window)
    }

    pub fn is_civil(self) -> bool {
        self.include_current.is_some() || matches!(self.unit, Month | Quarter | Year)
    }

    pub fn seconds(self) -> Option<i64> {
        if self.is_civil() {
            return None;
        }
        self.size.checked_mul(match self.unit {
            Second => 1,
            Minute => 60,
            Hour => 3600,
            Day => 86400,
            Week => 604800,
            _ => return None,
        })
    }

    pub fn normalized(self) -> V {
        let short = format!(
            "{}{}",
            self.size,
            UNITS.iter().find(|u| u.0 == self.unit).unwrap().1
        );
        match self.include_current {
            Some(include) => json!({"calendar":short,"include_current":include}),
            None => json!(short),
        }
    }
}

/// Convert a fixed rolling duration to seconds. Months require an evaluation date.
pub fn window_seconds(s: &str) -> Result<i64> {
    Window::parse(&json!(s))?.seconds().ok_or_else(invalid)
}
