//! Pure-Rust cron expression parser and schedule iterator (5-, 6-, and 7-field + `@` shorthands).
//!
//! Zero external crate dependencies beyond `chrono`, eliminating `cron`/`phf`/`phf_macros` (`syn 2`).

use std::str::FromStr;

use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveDateTime, TimeZone, Timelike};

/// Parsed cron schedule supporting 5-field (`min hour dom month dow`),
/// 6-field (`sec min hour dom month dow`), 7-field (`sec min hour dom month dow year`),
/// and `@hourly` / `@daily` / `@midnight` / `@weekly` / `@monthly` / `@yearly` / `@annually`.
#[derive(Debug, Clone)]
pub(super) struct CronSchedule {
    seconds: u64, // bits 0..=59
    minutes: u64, // bits 0..=59
    hours: u32,   // bits 0..=23
    dom: u32,     // bits 1..=31
    months: u16,  // bits 1..=12
    dow: u8,      // bits 0..=6 (0 = Sun, 1 = Mon, ..., 6 = Sat)
    years: Option<Vec<i32>>,
    dom_wildcard: bool,
    dow_wildcard: bool,
}

impl CronSchedule {
    /// Return an iterator of scheduled timestamps strictly after `after` in the same timezone.
    pub(super) fn after<'a, Tz: TimeZone>(&'a self, after: &DateTime<Tz>) -> CronAfter<'a, Tz> {
        let tz = after.timezone();
        let next_naive = after.naive_local() + Duration::seconds(1);
        let next_naive = next_naive.with_nanosecond(0).unwrap_or(next_naive);
        CronAfter {
            schedule: self,
            tz,
            cursor: Some(next_naive),
        }
    }

    /// Return an iterator of upcoming scheduled timestamps strictly after now in `tz`.
    pub(super) fn upcoming<Tz: TimeZone>(&self, tz: Tz) -> CronAfter<'_, Tz> {
        let now = chrono::Utc::now().with_timezone(&tz);
        self.after(&now)
    }

    fn matches_day(&self, year: i32, month: u32, day: u32) -> bool {
        let Some(date) = NaiveDate::from_ymd_opt(year, month, day) else {
            return false;
        };
        let dom_hit = (self.dom & (1u32 << day)) != 0;
        let dow_idx = date.weekday().num_days_from_sunday() as u8;
        let dow_hit = (self.dow & (1u8 << dow_idx)) != 0;

        match (self.dom_wildcard, self.dow_wildcard) {
            (true, true) => true,
            (true, false) => dow_hit,
            (false, true) => dom_hit,
            // Standard Vixie cron: if both DOM and DOW are explicitly restricted, either match fires.
            (false, false) => dom_hit || dow_hit,
        }
    }

    fn next_naive(&self, start: NaiveDateTime) -> Option<NaiveDateTime> {
        let mut year = start.year();
        let mut month = start.month();
        let mut day = start.day();
        let mut hour = start.hour();
        let mut minute = start.minute();
        let mut second = start.second();

        let max_year = self
            .years
            .as_ref()
            .and_then(|ys| ys.last().copied())
            .unwrap_or_else(|| year.saturating_add(100));

        while year <= max_year {
            if let Some(ref ys) = self.years {
                match ys.iter().find(|&&y| y >= year).copied() {
                    Some(next_y) if next_y > year => {
                        year = next_y;
                        month = 1;
                        day = 1;
                        hour = 0;
                        minute = 0;
                        second = 0;
                    }
                    Some(_) => {}
                    None => return None,
                }
            }

            let Some(m) = next_set_u16(self.months, month as u8, 12) else {
                year += 1;
                month = 1;
                day = 1;
                hour = 0;
                minute = 0;
                second = 0;
                continue;
            };
            if u32::from(m) != month {
                month = u32::from(m);
                day = 1;
                hour = 0;
                minute = 0;
                second = 0;
            }

            let dim = days_in_month(year, month);
            let mut found_day = None;
            for d in day..=dim {
                if self.matches_day(year, month, d) {
                    found_day = Some(d);
                    break;
                }
            }
            let Some(d) = found_day else {
                month += 1;
                if month > 12 {
                    year += 1;
                    month = 1;
                }
                day = 1;
                hour = 0;
                minute = 0;
                second = 0;
                continue;
            };
            if d != day {
                day = d;
                hour = 0;
                minute = 0;
                second = 0;
            }

            let Some(h) = next_set_u32(self.hours, hour as u8, 23) else {
                day += 1;
                if day > dim {
                    month += 1;
                    if month > 12 {
                        year += 1;
                        month = 1;
                    }
                    day = 1;
                }
                hour = 0;
                minute = 0;
                second = 0;
                continue;
            };
            if h != hour {
                hour = h;
                minute = 0;
                second = 0;
            }

            let Some(min) = next_set_u64(self.minutes, minute as u8, 59) else {
                hour += 1;
                if hour > 23 {
                    day += 1;
                    if day > dim {
                        month += 1;
                        if month > 12 {
                            year += 1;
                            month = 1;
                        }
                        day = 1;
                    }
                    hour = 0;
                }
                minute = 0;
                second = 0;
                continue;
            };
            if min != minute {
                minute = min;
                second = 0;
            }

            let Some(sec) = next_set_u64(self.seconds, second as u8, 59) else {
                minute += 1;
                if minute > 59 {
                    hour += 1;
                    if hour > 23 {
                        day += 1;
                        if day > dim {
                            month += 1;
                            if month > 12 {
                                year += 1;
                                month = 1;
                            }
                            day = 1;
                        }
                        hour = 0;
                    }
                    minute = 0;
                }
                second = 0;
                continue;
            };

            let date = NaiveDate::from_ymd_opt(year, month, day)?;
            return date.and_hms_opt(hour, minute, sec);
        }

        None
    }
}

pub(super) struct CronAfter<'a, Tz: TimeZone> {
    schedule: &'a CronSchedule,
    tz: Tz,
    cursor: Option<NaiveDateTime>,
}

impl<Tz: TimeZone> Iterator for CronAfter<'_, Tz> {
    type Item = DateTime<Tz>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let start = self.cursor?;
            let next_naive = self.schedule.next_naive(start)?;
            self.cursor = Some(next_naive + Duration::seconds(1));

            // Map local wall-clock time to Tz; if inside a DST spring-forward gap, skip forward.
            match self.tz.from_local_datetime(&next_naive) {
                chrono::LocalResult::Single(dt) => return Some(dt),
                chrono::LocalResult::Ambiguous(earliest, _) => return Some(earliest),
                chrono::LocalResult::None => continue,
            }
        }
    }
}

impl FromStr for CronSchedule {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let trimmed = raw.trim();
        let expanded = match trimmed.to_ascii_lowercase().as_str() {
            "@yearly" | "@annually" => "0 0 0 1 1 *",
            "@monthly" => "0 0 0 1 * *",
            "@weekly" => "0 0 0 * * SUN",
            "@daily" | "@midnight" => "0 0 0 * * *",
            "@hourly" => "0 0 * * * *",
            _ => trimmed,
        };

        let parts: Vec<&str> = expanded.split_whitespace().collect();
        let (sec_f, min_f, hour_f, dom_f, month_f, dow_f, year_f) = match parts.len() {
            5 => ("0", parts[0], parts[1], parts[2], parts[3], parts[4], None),
            6 => (
                parts[0], parts[1], parts[2], parts[3], parts[4], parts[5], None,
            ),
            7 => (
                parts[0],
                parts[1],
                parts[2],
                parts[3],
                parts[4],
                parts[5],
                Some(parts[6]),
            ),
            n => {
                return Err(format!(
                    "expected 5, 6, or 7 fields in cron expression, found {n}"
                ));
            }
        };

        let seconds = parse_u64_field(sec_f, 0, 59, parse_plain_num)?;
        let minutes = parse_u64_field(min_f, 0, 59, parse_plain_num)?;
        let hours = parse_u64_field(hour_f, 0, 23, parse_plain_num)? as u32;
        let dom_wildcard = dom_f == "*" || dom_f == "?";
        let dom = parse_u64_field(dom_f, 1, 31, parse_plain_num)? as u32;
        let months = parse_u64_field(month_f, 1, 12, parse_month_token)? as u16;
        let dow_wildcard = dow_f == "*" || dow_f == "?";
        let dow = parse_dow_field(dow_f)?;

        let years = match year_f {
            None | Some("*" | "?") => None,
            Some(yf) => {
                let mut ys = parse_year_field(yf)?;
                ys.sort_unstable();
                ys.dedup();
                if ys.is_empty() {
                    return Err("year field matched no valid years".into());
                }
                Some(ys)
            }
        };

        Ok(Self {
            seconds,
            minutes,
            hours,
            dom,
            months,
            dow,
            years,
            dom_wildcard,
            dow_wildcard,
        })
    }
}

fn parse_plain_num(tok: &str) -> Result<u32, String> {
    tok.parse::<u32>()
        .map_err(|_| format!("invalid integer token `{tok}`"))
}

fn parse_month_token(tok: &str) -> Result<u32, String> {
    match tok.to_ascii_uppercase().as_str() {
        "JAN" => Ok(1),
        "FEB" => Ok(2),
        "MAR" => Ok(3),
        "APR" => Ok(4),
        "MAY" => Ok(5),
        "JUN" => Ok(6),
        "JUL" => Ok(7),
        "AUG" => Ok(8),
        "SEP" => Ok(9),
        "OCT" => Ok(10),
        "NOV" => Ok(11),
        "DEC" => Ok(12),
        _ => parse_plain_num(tok),
    }
}

fn parse_dow_token(tok: &str) -> Result<u32, String> {
    match tok.to_ascii_uppercase().as_str() {
        "SUN" => Ok(0),
        "MON" => Ok(1),
        "TUE" => Ok(2),
        "WED" => Ok(3),
        "THU" => Ok(4),
        "FRI" => Ok(5),
        "SAT" => Ok(6),
        _ => {
            let n = parse_plain_num(tok)?;
            if n == 7 {
                Ok(0)
            } else if n <= 6 {
                Ok(n)
            } else {
                Err(format!("weekday `{tok}` out of range 0..=7"))
            }
        }
    }
}

fn parse_u64_field(
    field: &str,
    min: u32,
    max: u32,
    parse_tok: fn(&str) -> Result<u32, String>,
) -> Result<u64, String> {
    if field.is_empty() {
        return Err("empty cron field".into());
    }
    let mut mask = 0u64;
    for part in field.split(',') {
        let (base, step) = match part.split_once('/') {
            Some((b, s)) => {
                let st = s
                    .parse::<u32>()
                    .map_err(|_| format!("invalid step `{s}`"))?;
                if st == 0 {
                    return Err("cron step must be >= 1".into());
                }
                (b, st)
            }
            None => (part, 1),
        };

        let (start, end) = if base == "*" || base == "?" {
            (min, max)
        } else if let Some((a, b)) = base.split_once('-') {
            let s = parse_tok(a)?;
            let e = parse_tok(b)?;
            if s < min || s > max || e < min || e > max || s > e {
                return Err(format!("invalid range `{base}` (allowed {min}..={max})"));
            }
            (s, e)
        } else {
            let v = parse_tok(base)?;
            if v < min || v > max {
                return Err(format!("value `{base}` out of range {min}..={max}"));
            }
            if part.contains('/') {
                (v, max)
            } else {
                (v, v)
            }
        };

        let mut cur = start;
        while cur <= end {
            mask |= 1u64 << cur;
            cur = cur.saturating_add(step);
        }
    }

    if mask == 0 {
        return Err(format!("cron field `{field}` matched no values"));
    }
    Ok(mask)
}

fn parse_dow_field(field: &str) -> Result<u8, String> {
    if field.is_empty() {
        return Err("empty weekday field".into());
    }
    let mut mask = 0u8;
    for part in field.split(',') {
        let (base, step) = match part.split_once('/') {
            Some((b, s)) => {
                let st = s
                    .parse::<u32>()
                    .map_err(|_| format!("invalid weekday step `{s}`"))?;
                if st == 0 {
                    return Err("weekday step must be >= 1".into());
                }
                (b, st)
            }
            None => (part, 1),
        };

        if base == "*" || base == "?" {
            let mut cur = 0u32;
            while cur <= 6 {
                mask |= 1u8 << cur;
                cur = cur.saturating_add(step);
            }
        } else if let Some((a, b)) = base.split_once('-') {
            let s = parse_dow_token(a)?;
            let e = parse_dow_token(b)?;
            if s <= e {
                let mut cur = s;
                while cur <= e {
                    mask |= 1u8 << cur;
                    cur = cur.saturating_add(step);
                }
            } else {
                // Wrap-around range like FRI-MON (5, 6, 0, 1)
                let span = (7 - s) + e;
                let mut offset = 0u32;
                while offset <= span {
                    let d = (s + offset) % 7;
                    mask |= 1u8 << d;
                    offset = offset.saturating_add(step);
                }
            }
        } else {
            let v = parse_dow_token(base)?;
            if part.contains('/') {
                let mut cur = v;
                while cur <= 6 {
                    mask |= 1u8 << cur;
                    cur = cur.saturating_add(step);
                }
            } else {
                mask |= 1u8 << v;
            }
        }
    }

    if mask == 0 {
        return Err(format!("weekday field `{field}` matched no values"));
    }
    Ok(mask)
}

fn parse_year_field(field: &str) -> Result<Vec<i32>, String> {
    let mut years = Vec::new();
    for part in field.split(',') {
        let (base, step) = match part.split_once('/') {
            Some((b, s)) => {
                let st = s
                    .parse::<i32>()
                    .map_err(|_| format!("invalid year step `{s}`"))?;
                if st <= 0 {
                    return Err("year step must be >= 1".into());
                }
                (b, st)
            }
            None => (part, 1),
        };
        let (start, end) = if base == "*" || base == "?" {
            (1970, 2199)
        } else if let Some((a, b)) = base.split_once('-') {
            let s = a
                .parse::<i32>()
                .map_err(|_| format!("invalid year `{a}`"))?;
            let e = b
                .parse::<i32>()
                .map_err(|_| format!("invalid year `{b}`"))?;
            if !(1970..=2999).contains(&s) || !(1970..=2999).contains(&e) || s > e {
                return Err(format!("invalid year range `{base}`"));
            }
            (s, e)
        } else {
            let y = base
                .parse::<i32>()
                .map_err(|_| format!("invalid year `{base}`"))?;
            if !(1970..=2999).contains(&y) {
                return Err(format!("year `{y}` out of range 1970..=2999"));
            }
            (y, y)
        };
        let mut cur = start;
        while cur <= end {
            years.push(cur);
            cur = cur.saturating_add(step);
        }
    }
    Ok(years)
}

fn next_set_u64(mask: u64, from: u8, max: u8) -> Option<u32> {
    for v in from..=max {
        if (mask & (1u64 << v)) != 0 {
            return Some(u32::from(v));
        }
    }
    None
}

fn next_set_u32(mask: u32, from: u8, max: u8) -> Option<u32> {
    for v in from..=max {
        if (mask & (1u32 << v)) != 0 {
            return Some(u32::from(v));
        }
    }
    None
}

fn next_set_u16(mask: u16, from: u8, max: u8) -> Option<u8> {
    (from..=max).find(|&v| (mask & (1u16 << v)) != 0)
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let (next_y, next_m) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let next_first = NaiveDate::from_ymd_opt(next_y, next_m, 1);
    let this_first = NaiveDate::from_ymd_opt(year, month, 1);
    match (next_first, this_first) {
        (Some(n), Some(t)) => (n - t).num_days() as u32,
        _ => 30,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_dow_field_large_step_saturates_without_overflow_or_wrap() {
        assert_eq!(parse_dow_field("1/4294967295").unwrap(), 1u8 << 1);
        assert_eq!(parse_dow_field("MON-FRI/4294967295").unwrap(), 1u8 << 1);
        assert_eq!(parse_dow_field("FRI-MON/4294967295").unwrap(), 1u8 << 5);
    }
}
