//! Five-field cron in the Chum's bundled time zone (SPEC §6.2).
use openchums_protocol::{EpochMs, ErrorCode, ErrorEnvelope, TimeZone};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CronSchedule {
    source: String,
    minutes: Vec<i8>,
    hours: Vec<i8>,
    days_of_month: BTreeSet<i8>,
    months: BTreeSet<i8>,
    days_of_week: BTreeSet<i8>,
    dom_restricted: bool,
    dow_restricted: bool,
}
impl CronSchedule {
    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn minutes(&self) -> &[i8] {
        &self.minutes
    }
    pub fn hours(&self) -> &[i8] {
        &self.hours
    }
    pub fn days_of_month(&self) -> &BTreeSet<i8> {
        &self.days_of_month
    }
    pub fn months(&self) -> &BTreeSet<i8> {
        &self.months
    }
    pub fn days_of_week(&self) -> &BTreeSet<i8> {
        &self.days_of_week
    }
    pub fn dom_restricted(&self) -> bool {
        self.dom_restricted
    }
    pub fn dow_restricted(&self) -> bool {
        self.dow_restricted
    }
}

const MONTH_NAMES: &[&str] = &[
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
];
const DAY_NAMES: &[&str] = &["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];
const MAX_SCAN_DAYS: usize = 366 * 8;

pub(crate) fn invalid(message: impl Into<String>) -> ErrorEnvelope {
    ErrorEnvelope::new(ErrorCode::InvalidArgument, message).expect("nonempty domain error")
}
pub(crate) fn js_space(c: char) -> bool {
    matches!(c, '\u{0009}'..='\u{000d}' | ' ' | '\u{00a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}
// Number(step), unlike cron field values, accepts JS radix, sign, exponent and decimal spellings.
fn step_number(s: &str) -> f64 {
    let s = s.trim_matches(js_space);
    if s.is_empty() {
        return 0.0;
    }
    for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(digits) = s.to_ascii_lowercase().strip_prefix(prefix) {
            if digits.is_empty() {
                return f64::NAN;
            }
            let mut n = 0.0;
            for c in digits.chars() {
                let Some(digit) = c.to_digit(radix) else {
                    return f64::NAN;
                };
                n = n * f64::from(radix) + f64::from(digit);
            }
            return n;
        }
    }
    // Rust's inf/NaN spellings cannot be valid positive finite steps either.
    s.parse::<f64>().unwrap_or(f64::NAN)
}
fn parse_value(s: &str, names: &[&str], offset: i8) -> f64 {
    if let Some(i) = names.iter().position(|name| *name == s.to_uppercase()) {
        return i as f64 + f64::from(offset);
    }
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return f64::NAN;
    }
    s.parse::<f64>().unwrap_or(f64::NAN)
}
fn parse_field(field: &str, min: i8, max: i8, names: &[&str], offset: i8) -> Result<Vec<i8>, String> {
    let mut values = BTreeSet::new();
    for part in field.split(',') {
        let terms: Vec<_> = part.split('/').collect();
        if terms.len() > 2 || terms[0].is_empty() {
            return Err(format!("bad term \"{part}\""));
        }
        let step = terms.get(1).map_or(1.0, |s| step_number(s));
        if !step.is_finite() || step.fract() != 0.0 || step < 1.0 {
            return Err(format!("bad step in \"{part}\""));
        }
        let range = terms[0];
        let (lo, hi) = if range == "*" {
            (f64::from(min), f64::from(max))
        } else {
            let bounds: Vec<_> = range.split('-').collect();
            if bounds.len() > 2 {
                return Err(format!("bad range \"{range}\""));
            }
            let lo = parse_value(bounds[0], names, offset);
            let hi = bounds
                .get(1)
                .map_or(if terms.len() == 1 { lo } else { f64::from(max) }, |s| {
                    parse_value(s, names, offset)
                });
            (lo, hi)
        };
        if !lo.is_finite() || !hi.is_finite() || lo < f64::from(min) || hi > f64::from(max) || lo > hi {
            return Err(format!("\"{part}\" is outside {min}-{max}"));
        }
        let mut v = lo;
        while v <= hi {
            values.insert(v as i8);
            v += step;
        }
    }
    Ok(values.into_iter().collect())
}

pub fn parse_cron(source: &str) -> Result<CronSchedule, ErrorEnvelope> {
    let fields: Vec<_> = source.split(js_space).filter(|s| !s.is_empty()).collect();
    if fields.len() != 5 {
        return Err(invalid(format!("cron \"{source}\" must have five fields")));
    }
    let mut parsed = Vec::new();
    for (i, (min, max, names, offset)) in [
        (0, 59, &[][..], 0),
        (0, 23, &[][..], 0),
        (1, 31, &[][..], 0),
        (1, 12, MONTH_NAMES, 1),
        (0, 7, DAY_NAMES, 0),
    ]
    .into_iter()
    .enumerate()
    {
        parsed.push(
            parse_field(fields[i], min, max, names, offset)
                .map_err(|e| invalid(format!("cron \"{source}\" field {}: {e}", i + 1)))?,
        );
    }
    let mut it = parsed.into_iter();
    Ok(CronSchedule {
        source: source.into(),
        minutes: it.next().unwrap(),
        hours: it.next().unwrap(),
        days_of_month: it.next().unwrap().into_iter().collect(),
        months: it.next().unwrap().into_iter().collect(),
        days_of_week: it.next().unwrap().into_iter().map(|d| d % 7).collect(),
        dom_restricted: fields[2] != "*" && !fields[2].starts_with("*/"),
        dow_restricted: fields[4] != "*" && !fields[4].starts_with("*/"),
    })
}
// Gregorian dates, weekdays and the bundled zones' future POSIX rules repeat every 400 years.
// Fold only the far future into 8000..8399 (well beyond every concrete tzdb transition), carrying
// an exact millisecond shift. This preserves Temporal's range without Jiff's ±9999-year limit.
const CYCLE_MS: i64 = 146_097 * 86_400_000;
const YEAR_8000_MS: i64 = 190_288_396_800_000;
const TEMPORAL_MAX_MS: i64 = 8_640_000_000_000_000;
#[derive(Clone, Copy)]
struct CalendarDay {
    date: jiff::civil::Date,
    shift: i64,
}
impl CalendarDay {
    fn key(self) -> (i64, i8, i8) {
        (
            i64::from(self.date.year()) + (self.shift / CYCLE_MS) * 400,
            self.date.month(),
            self.date.day(),
        )
    }
    fn advance(&mut self) -> Result<(), ErrorEnvelope> {
        self.date = self.date.tomorrow().map_err(calendar_error)?;
        if self.key() > (275_760, 9, 13) {
            return Err(invalid("date is outside the Temporal range"));
        }
        if self.date.year() >= 8400 {
            self.date = self
                .date
                .with()
                .year(self.date.year() - 400)
                .build()
                .map_err(calendar_error)?;
            self.shift += CYCLE_MS;
        }
        Ok(())
    }
}
fn date_at(t: EpochMs, zone: &jiff::tz::TimeZone) -> Result<CalendarDay, ErrorEnvelope> {
    if t.get() > TEMPORAL_MAX_MS {
        return Err(invalid("instant is outside the Temporal range"));
    }
    let shift = if t.get() >= YEAR_8000_MS + CYCLE_MS {
        ((t.get() - YEAR_8000_MS) / CYCLE_MS) * CYCLE_MS
    } else {
        0
    };
    let date = jiff::Timestamp::from_millisecond(t.get() - shift)
        .map_err(calendar_error)?
        .to_zoned(zone.clone())
        .date();
    Ok(CalendarDay { date, shift })
}
fn calendar_error(_: jiff::Error) -> ErrorEnvelope {
    invalid("instant is outside the supported calendar range")
}
fn fire_times_on_day(
    s: &CronSchedule,
    day: CalendarDay,
    tz: &jiff::tz::TimeZone,
) -> Result<BTreeSet<i64>, ErrorEnvelope> {
    let mut out = BTreeSet::new();
    let dom = s.days_of_month.contains(&day.date.day());
    let dow = s
        .days_of_week
        .contains(&day.date.weekday().to_sunday_zero_offset());
    let matches = if s.dom_restricted && s.dow_restricted {
        dom || dow
    } else {
        dom && dow
    };
    if !s.months.contains(&day.date.month()) || !matches {
        return Ok(out);
    }
    for &hour in &s.hours {
        for &minute in &s.minutes {
            // Jiff's default is explicitly compatible: later for gaps, earlier for overlaps.
            let local = day.date.at(hour, minute, 0, 0);
            let t = tz
                .to_ambiguous_zoned(local)
                .compatible()
                .map_err(calendar_error)?;
            let instant = t.timestamp().as_millisecond() + day.shift;
            if instant > TEMPORAL_MAX_MS {
                return Err(invalid("fire time is outside the Temporal range"));
            }
            out.insert(instant);
        }
    }
    Ok(out)
}
/// Fire instants in `(after, until]`, ascending and deduplicated after compatible DST resolution.
pub fn fire_times_between(
    s: &CronSchedule,
    tz: &TimeZone,
    after: EpochMs,
    until: EpochMs,
) -> Result<Vec<EpochMs>, ErrorEnvelope> {
    if until <= after {
        return Ok(vec![]);
    }
    let zone = tz.to_jiff();
    let mut day = date_at(after, &zone)?;
    day.date = day.date.yesterday().map_err(calendar_error)?;
    let end = date_at(until, &zone)?;
    let mut out = BTreeSet::new();
    loop {
        for t in fire_times_on_day(s, day, &zone)? {
            if t > after.get() && t <= until.get() {
                out.insert(EpochMs::new(t).expect("bounded by valid interval"));
            }
        }
        day.advance()?;
        if day.key() > end.key() {
            break;
        }
    }
    Ok(out.into_iter().collect())
}
/// First fire strictly after `after`; examines exactly 366 * 8 local days starting the previous day.
pub fn next_fire_time(
    s: &CronSchedule,
    tz: &TimeZone,
    after: EpochMs,
) -> Result<Option<EpochMs>, ErrorEnvelope> {
    let zone = tz.to_jiff();
    let mut day = date_at(after, &zone)?;
    day.date = day.date.yesterday().map_err(calendar_error)?;
    for _ in 0..MAX_SCAN_DAYS {
        if let Some(t) = fire_times_on_day(s, day, &zone)?
            .into_iter()
            .find(|t| *t > after.get())
        {
            return EpochMs::new(t)
                .map(Some)
                .map_err(|_| invalid("fire time is outside the supported instant range"));
        }
        day.advance()?;
    }
    Ok(None)
}
#[cfg(test)]
#[path = "cron_tests.rs"]
mod tests;
