//! Five-field cron expressions: `minute hour day-of-month month day-of-week`.
//!
//! Each field takes `*`, `a`, `a-b`, `a-b/n`, `*/n` and comma lists of
//! those; months and weekdays also take names (`jan`, `mon`), and both `0` and
//! `7` are Sunday. `@yearly`, `@monthly`, `@weekly`, `@daily`/`@midnight` and
//! `@hourly` stand for their usual expressions. When both day fields are
//! restricted a day matches either one, as in Vixie cron.

use jiff::civil::DateTime;
use jiff::{ToSpan, Zoned};

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const WEEKDAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

/// A parsed expression: the allowed values of each field as a bit set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cron {
    minutes: u64,
    hours: u32,
    days: u32,
    months: u16,
    weekdays: u8,
    /// Whether the day-of-month field is anything but a bare `*`.
    days_restricted: bool,
    weekdays_restricted: bool,
}

struct Field {
    name: &'static str,
    min: u32,
    max: u32,
    names: &'static [&'static str],
    /// The value the first name stands for.
    names_from: u32,
}

const FIELDS: [Field; 5] = [
    Field {
        name: "minute",
        min: 0,
        max: 59,
        names: &[],
        names_from: 0,
    },
    Field {
        name: "hour",
        min: 0,
        max: 23,
        names: &[],
        names_from: 0,
    },
    Field {
        name: "day-of-month",
        min: 1,
        max: 31,
        names: &[],
        names_from: 0,
    },
    Field {
        name: "month",
        min: 1,
        max: 12,
        names: &MONTHS,
        names_from: 1,
    },
    Field {
        name: "day-of-week",
        min: 0,
        max: 7,
        names: &WEEKDAYS,
        names_from: 0,
    },
];

impl Cron {
    pub fn parse(expression: &str) -> Result<Self, String> {
        let expression = expression.trim();
        let expanded = match expression.to_ascii_lowercase().as_str() {
            "@yearly" | "@annually" => "0 0 1 1 *".to_string(),
            "@monthly" => "0 0 1 * *".to_string(),
            "@weekly" => "0 0 * * 0".to_string(),
            "@daily" | "@midnight" => "0 0 * * *".to_string(),
            "@hourly" => "0 * * * *".to_string(),
            other if other.starts_with('@') => {
                return Err(format!("Unknown macro `{expression}`"));
            }
            _ => expression.to_string(),
        };
        let parts: Vec<&str> = expanded.split_whitespace().collect();
        if parts.len() != 5 {
            return Err(format!(
                "Expected 5 fields (minute hour day-of-month month day-of-week), got {}",
                parts.len()
            ));
        }
        let mut sets = [0u64; 5];
        for (i, (part, field)) in parts.iter().zip(FIELDS.iter()).enumerate() {
            sets[i] = parse_field(part, field)?;
        }
        // Sunday is 0 and 7.
        if sets[4] & (1 << 7) != 0 {
            sets[4] = (sets[4] & !(1 << 7)) | 1;
        }
        Ok(Self {
            minutes: sets[0],
            hours: sets[1] as u32,
            days: sets[2] as u32,
            months: sets[3] as u16,
            weekdays: sets[4] as u8,
            days_restricted: parts[2] != "*",
            weekdays_restricted: parts[4] != "*",
        })
    }

    /// Whether the minute `at` falls in is one the expression fires on.
    pub fn matches(&self, at: DateTime) -> bool {
        let bit = |set: u64, v: i8| set & (1u64 << v as u32) != 0;
        if !bit(self.minutes, at.minute())
            || !bit(self.hours as u64, at.hour())
            || !bit(self.months as u64, at.month())
        {
            return false;
        }
        let day = bit(self.days as u64, at.day());
        let weekday = bit(self.weekdays as u64, at.weekday().to_sunday_zero_offset());
        if self.days_restricted && self.weekdays_restricted {
            day || weekday
        } else {
            day && weekday
        }
    }

    /// The first minute strictly after `after` the expression fires on, in
    /// `after`'s time zone. `None` when none comes within four years (an
    /// expression like `0 0 31 2 *`).
    pub fn next_after(&self, after: &Zoned) -> Option<Zoned> {
        let tz = after.time_zone().clone();
        let mut at = after
            .datetime()
            .with()
            .second(0)
            .subsec_nanosecond(0)
            .build()
            .ok()?;
        let end = at.checked_add(4.years()).ok()?;
        at = at.checked_add(1.minute()).ok()?;
        while at < end {
            if !self.day_matches(at) {
                at = at
                    .date()
                    .tomorrow()
                    .ok()?
                    .to_datetime(jiff::civil::Time::midnight());
                continue;
            }
            if self.matches(at) {
                return at.to_zoned(tz.clone()).ok();
            }
            at = at.checked_add(1.minute()).ok()?;
        }
        None
    }

    fn day_matches(&self, at: DateTime) -> bool {
        let bit = |set: u64, v: i8| set & (1u64 << v as u32) != 0;
        if !bit(self.months as u64, at.month()) {
            return false;
        }
        let day = bit(self.days as u64, at.day());
        let weekday = bit(self.weekdays as u64, at.weekday().to_sunday_zero_offset());
        if self.days_restricted && self.weekdays_restricted {
            day || weekday
        } else {
            day && weekday
        }
    }
}

fn parse_field(text: &str, field: &Field) -> Result<u64, String> {
    let mut set = 0u64;
    for item in text.split(',') {
        if item.is_empty() {
            return Err(format!("Empty item in {} `{text}`", field.name));
        }
        let (range, step) = match item.split_once('/') {
            Some((range, step)) => {
                let step: u32 = step
                    .parse()
                    .map_err(|_| format!("Bad step `{step}` in {} `{text}`", field.name))?;
                if step == 0 {
                    return Err(format!(
                        "Step must be at least 1 in {} `{text}`",
                        field.name
                    ));
                }
                (range, step)
            }
            None => (item, 1),
        };
        let (start, end) = if range == "*" {
            (field.min, field.max)
        } else if let Some((a, b)) = range.split_once('-') {
            (value(a, field)?, value(b, field)?)
        } else {
            let v = value(range, field)?;
            // `5/15` runs from 5 to the end of the field, as in Vixie cron.
            if item.contains('/') {
                (v, field.max)
            } else {
                (v, v)
            }
        };
        if start > end {
            return Err(format!("Range `{range}` runs backwards in {}", field.name));
        }
        let mut v = start;
        while v <= end {
            set |= 1 << v;
            v += step;
        }
    }
    Ok(set)
}

fn value(text: &str, field: &Field) -> Result<u32, String> {
    let lower = text.to_ascii_lowercase();
    if let Some(i) = field.names.iter().position(|n| *n == lower) {
        return Ok(field.names_from + i as u32);
    }
    let v: u32 = text
        .parse()
        .map_err(|_| format!("Bad value `{text}` in {}", field.name))?;
    if v < field.min || v > field.max {
        return Err(format!(
            "Value {v} out of range [{}-{}] in {}",
            field.min, field.max, field.name
        ));
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    fn at(y: i16, mo: i8, d: i8, h: i8, mi: i8) -> DateTime {
        date(y, mo, d).at(h, mi, 0, 0)
    }

    #[test]
    fn plain_fields_match_their_minute() {
        let c = Cron::parse("30 9 * * *").unwrap();
        assert!(c.matches(at(2026, 12, 2, 9, 30)));
        assert!(!c.matches(at(2026, 12, 2, 9, 31)));
    }

    #[test]
    fn steps_ranges_lists_and_names() {
        let c = Cron::parse("*/15 9-17 * jan,dec mon-fri").unwrap();
        // 2026-12-02 is a Wednesday.
        assert!(c.matches(at(2026, 12, 2, 9, 45)));
        assert!(!c.matches(at(2026, 12, 2, 9, 50)));
        assert!(!c.matches(at(2026, 12, 6, 9, 45)), "a Sunday");
        assert!(!c.matches(at(2026, 11, 2, 9, 45)), "November");
        let c = Cron::parse("5/20 * * * *").unwrap();
        assert!(c.matches(at(2026, 1, 1, 0, 25)));
        assert!(!c.matches(at(2026, 1, 1, 0, 0)));
    }

    #[test]
    fn sunday_is_zero_and_seven() {
        let sun = at(2026, 12, 6, 0, 0);
        assert!(Cron::parse("0 0 * * 7").unwrap().matches(sun));
        assert!(Cron::parse("0 0 * * sun").unwrap().matches(sun));
        assert!(Cron::parse("@weekly").unwrap().matches(sun));
    }

    #[test]
    fn restricted_day_fields_match_either() {
        // The 1st, or any Monday.
        let c = Cron::parse("0 0 1 * mon").unwrap();
        assert!(c.matches(at(2026, 12, 1, 0, 0)), "the 1st, a Tuesday");
        assert!(c.matches(at(2026, 12, 7, 0, 0)), "a Monday");
        assert!(!c.matches(at(2026, 12, 8, 0, 0)));
        // A starred day-of-week leaves the day-of-month in charge.
        let c = Cron::parse("0 0 1 * *").unwrap();
        assert!(!c.matches(at(2026, 12, 7, 0, 0)));
    }

    #[test]
    fn bad_expressions_say_why() {
        assert!(
            Cron::parse("* * *")
                .unwrap_err()
                .contains("Expected 5 fields")
        );
        assert!(
            Cron::parse("61 * * * *")
                .unwrap_err()
                .contains("out of range")
        );
        assert!(
            Cron::parse("*/0 * * * *")
                .unwrap_err()
                .contains("at least 1")
        );
        assert!(
            Cron::parse("5-1 * * * *")
                .unwrap_err()
                .contains("backwards")
        );
        assert!(Cron::parse("@reboot").is_err());
    }

    #[test]
    fn the_next_fire_is_strictly_later() {
        let tz = jiff::tz::TimeZone::UTC;
        let now = at(2026, 12, 2, 9, 30).to_zoned(tz.clone()).unwrap();
        let c = Cron::parse("30 9 * * mon-fri").unwrap();
        let next = c.next_after(&now).unwrap();
        assert_eq!(next.datetime(), at(2026, 12, 3, 9, 30));
        let c = Cron::parse("0 0 1 1 *").unwrap();
        assert_eq!(c.next_after(&now).unwrap().datetime(), at(2027, 1, 1, 0, 0));
        assert!(
            Cron::parse("0 0 31 2 *")
                .unwrap()
                .next_after(&now)
                .is_none()
        );
    }
}
