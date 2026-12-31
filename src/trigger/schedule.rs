//! UTC schedules use five numeric cron fields and signed Unix minutes.
//! Matching includes the given minute. A preview starts strictly after it.

use anyhow::{Result, anyhow, ensure};

const DAY: i64 = 1440;

#[derive(Clone, Debug)]
pub struct Schedule {
    minutes: Field,
    hours: Field,
    days: Field,
    months: Field,
    weekdays: Field,
}

impl Schedule {
    /// Fields accept numbers, lists, ascending ranges, `*`, and positive
    /// steps on ranges or wildcards. Sunday is 0 or 7.
    /// Use `*` for at least one of day-of-month and weekday. This avoids
    /// silently choosing between the two interpretations of restricted days.
    pub fn parse(expr: &str) -> Result<Self> {
        ensure!(expr.len() <= 256, "Max 256 bytes of UTC cron");
        ensure!(expr.is_ascii(), "ASCII digits only for UTC cron");
        ensure!(
            expr.bytes().all(|b| b == b'\t' || !b.is_ascii_control()),
            "Use one line for UTC cron"
        );
        let parts: Vec<_> = expr.split_ascii_whitespace().collect();
        let &[minute, hour, day, month, weekday] = parts.as_slice() else {
            anyhow::bail!("Use five UTC fields (minute hour day month weekday)");
        };
        let mut schedule = Self {
            minutes: Field::parse(minute, "minute", 0, 59)?,
            hours: Field::parse(hour, "hour", 0, 23)?,
            days: Field::parse(day, "day", 1, 31)?,
            months: Field::parse(month, "month", 1, 12)?,
            weekdays: Field::parse(weekday, "weekday", 0, 7)?,
        };
        ensure!(day == "*" || weekday == "*", "Use * on day/weekday");
        // Expand ranges before treating Sunday 7 as Sunday 0.
        if schedule.weekdays.has(7) {
            schedule.weekdays.0 |= 1;
        }
        // February is longest in a leap year. Since the day field is
        // independent of weekday, checking the earliest selected day suffices.
        ensure!(
            (1..=12)
                .any(|m| schedule.months.has(m) && schedule.days.first() <= month_length(2000, m)),
            "No matching dates in the selected months"
        );
        Ok(schedule)
    }

    pub(super) fn next_utc(&self, mut after: i64) -> Vec<String> {
        std::iter::from_fn(|| {
            after = self.next_after(after)?;
            Some(utc_label(after))
        })
        .take(3)
        .collect()
    }

    pub fn matches(&self, unix_minute: i64) -> bool {
        let time = unix_minute.rem_euclid(DAY) as u32;
        let date = Date::from_day(unix_minute.div_euclid(DAY));
        self.minutes.has(time % 60) && self.hours.has(time / 60) && self.on_date(date)
    }

    fn on_date(&self, date: Date) -> bool {
        self.months.has(date.month) && self.days.has(date.day) && self.weekdays.has(date.weekday)
    }

    fn time_at_or_after(&self, time: u32) -> Option<u32> {
        let hour = time / 60;
        if self.hours.has(hour)
            && let Some(minute) = self.minutes.at_or_after(time % 60)
        {
            return Some(hour * 60 + minute);
        }
        Some(self.hours.at_or_after(hour + 1)? * 60 + self.minutes.first())
    }

    /// First later occurrence, or None if it falls beyond the minute range.
    pub fn next_after(&self, unix_minute: i64) -> Option<i64> {
        let start = unix_minute.checked_add(1)?;
        let today = start.div_euclid(DAY);
        let time = start.rem_euclid(DAY) as u32;
        // Every selected month includes every weekday. The longest possible
        // gap is from one leap day to the next across a non-leap century.
        let mut offset = 0;
        while offset <= 8 * 366 {
            let date = Date::from_day(today + offset);
            if self.on_date(date)
                && let Some(next) = self.time_at_or_after(if offset == 0 { time } else { 0 })
            {
                // Relative arithmetic avoids constructing a midnight below i64::MIN.
                return start.checked_add(offset * DAY + i64::from(next) - i64::from(time));
            }
            offset += if self.months.has(date.month) {
                1
            } else {
                i64::from(month_length(date.year, date.month) - date.day + 1)
            };
        }
        None
    }
}

// One bit per accepted value. No field can exceed minute 59.
#[derive(Clone, Copy, Debug)]
struct Field(u64);

impl Field {
    fn parse(text: &str, name: &str, min: u32, max: u32) -> Result<Self> {
        let number = |text: &str, part: &str, low: u32, high: u32| {
            text.parse::<u32>()
                .ok()
                .filter(|n| text.bytes().all(|b| b.is_ascii_digit()) && (low..=high).contains(n))
                .ok_or_else(|| anyhow!("{name}{part} {low}–{high} · use numbers"))
        };
        let value = |s: &str| number(s, "", min, max);

        let mut bits = 0;
        for item in text.split(',') {
            let (span, step) = if let Some((span, step)) = item.split_once('/') {
                ensure!(
                    span == "*" || span.contains('-'),
                    "Use */step or a range in the cron {name} field"
                );
                (span, number(step, " step", 1, max - min + 1)?)
            } else {
                (item, 1)
            };
            let (start, end) = if span == "*" {
                (min, max)
            } else if let Some((first, last)) = span.split_once('-') {
                (value(first)?, value(last)?)
            } else {
                let one = value(span)?;
                (one, one)
            };
            ensure!(start <= end, "{name} range · low to high");
            for n in (start..=end).step_by(step as usize) {
                bits |= 1 << n;
            }
        }
        Ok(Self(bits))
    }

    fn has(self, value: u32) -> bool {
        self.0 & (1 << value) != 0
    }

    fn first(self) -> u32 {
        self.0.trailing_zeros()
    }

    fn at_or_after(self, value: u32) -> Option<u32> {
        let mask = self.0 & (u64::MAX << value);
        (mask != 0).then(|| mask.trailing_zeros())
    }
}

fn month_length(year: i64, month: u32) -> u32 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

#[derive(Clone, Copy)]
struct Date {
    year: i64,
    month: u32,
    day: u32,
    weekday: u32,
}

impl Date {
    fn from_day(unix_day: i64) -> Self {
        // Count from 0001-01-01, starting a new Gregorian cycle every 400
        // years. The last day of a cycle belongs to its final leap year.
        let days = unix_day + 719_162;
        let cycles = days.div_euclid(146_097);
        let mut left = days.rem_euclid(146_097);
        let centuries = (left / 36_524).min(3);
        left -= centuries * 36_524;
        let four_year_periods = left / 1_461;
        left %= 1_461;
        let years = (left / 365).min(3);
        let year = cycles * 400 + centuries * 100 + four_year_periods * 4 + years + 1;
        let mut day = (left - years * 365) as u32 + 1;
        let mut month = 1;
        while day > month_length(year, month) {
            day -= month_length(year, month);
            month += 1;
        }
        Self {
            year,
            month,
            day,
            weekday: (unix_day + 4).rem_euclid(7) as u32, // Epoch was Thursday.
        }
    }
}

pub fn utc_label(unix_minute: i64) -> String {
    let date = Date::from_day(unix_minute.div_euclid(DAY));
    let time = unix_minute.rem_euclid(DAY);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02} UTC",
        date.year,
        date.month,
        date.day,
        time / 60,
        time % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weekdays_skip_the_weekend_and_preview_is_exclusive() {
        let report = Schedule::parse("15 07 * * 1-5").unwrap();
        let friday = 29_979_795; // 2027-01-01 07:15 UTC
        let monday = 29_984_115;
        assert!(report.matches(friday));
        assert_eq!(report.next_after(friday - 1), Some(friday));
        assert_eq!(report.next_after(friday), Some(monday));
        assert!(!report.matches(friday + 1440));
        assert_eq!(utc_label(monday), "2027-01-04 07:15 UTC");
    }

    #[test]
    fn lists_ranges_and_steps_are_relative_to_their_start() {
        let schedule = Schedule::parse("5,10-35/10 8-12/2 * 1,6-8 7").unwrap();
        let sunday = 3 * 1440; // 1970-01-04
        let mut cursor = sunday - 1;
        for hour in [8, 10, 12] {
            for minute in [5, 10, 20, 30] {
                let expected = sunday + hour * 60 + minute;
                assert_eq!(schedule.next_after(cursor), Some(expected));
                assert!(schedule.matches(expected));
                cursor = expected;
            }
        }
        assert_eq!(schedule.next_after(cursor), Some(sunday + 7 * 1440 + 485));
        assert!(!schedule.matches(31 * 1440 + 485)); // Sunday in February
        let step = Schedule::parse("*/15 * */2 * *").unwrap();
        assert_eq!(step.next_after(0), Some(15));
        assert_eq!(step.next_after(1439), Some(2880));
    }

    #[test]
    fn sunday_aliases_and_negative_minutes() {
        for weekday in ["0", "7", "0,7", "6-7"] {
            let sunday = Schedule::parse(&format!("0 0 * * {weekday}")).unwrap();
            assert!(sunday.matches(-5760));
            assert_eq!(sunday.next_after(-5761), Some(-5760));
        }
        assert!(Schedule::parse("59 23 * * 3").unwrap().matches(-1));
        assert_eq!(utc_label(-1), "1969-12-31 23:59 UTC");
        assert_eq!(utc_label(0), "1970-01-01 00:00 UTC");
        assert_eq!(utc_label(29_979_900), "2027-01-01 09:00 UTC");
    }

    #[test]
    fn leap_day_can_be_eight_years_away() {
        let leap = Schedule::parse("0 0 29 2 *").unwrap();
        // Independently calculated UTC dates from Python datetime.
        for (minute, year) in [
            (-194_516_640, 1600),
            (15_863_040, 2000),
            (66_355_200, 2096),
            (70_561_440, 2104),
            (226_242_720, 2400),
        ] {
            assert_eq!(utc_label(minute), format!("{year}-02-29 00:00 UTC"));
            assert!(leap.matches(minute));
        }
        assert_eq!(leap.next_after(66_355_200), Some(70_561_440));
        assert_eq!(utc_label(68_459_040), "2100-03-01 00:00 UTC");
        let month_end = Schedule::parse("0 0 31 4,5 *").unwrap();
        assert_eq!(month_end.next_after(0), Some(150 * 1440));
    }

    #[test]
    fn malformed_ambiguous_and_impossible_schedules_fail_at_parse_time() {
        for (expr, reason) in [
            ("@daily", "five"),
            ("0 * * * * *", "five"),
            ("0 * * * MON", "weekday"),
            ("0 * * * 一", "ASCII"),
            ("0 * * * *\n", "line"),
            ("60 * * * *", "minute"),
            ("0 24 * * *", "hour"),
            ("0 0 0 * *", "day"),
            ("0 0 * 13 *", "month"),
            ("0 0 * * 8", "weekday"),
            ("0 0 1 * 1-5", "weekday"),
            ("0 0 */2 * 0", "weekday"),
            ("0 0 30 2 *", "date"),
            ("0 0 31 2,4,6 *", "date"),
            ("*/0 * * * *", "minute step"),
            ("* */25 * * *", "hour step"),
            ("* * * * */999999999999999", "weekday step"),
            ("1-5/ * * * *", "step"),
            ("*/2/3 * * * *", "step"),
            ("2/5 * * * *", "step"),
            ("9-3 * * * *", "range"),
            ("+1 * * * *", "minute"),
            ("1,,2 * * * *", "minute"),
            ("0 * * * 1-", "weekday"),
        ] {
            let error = Schedule::parse(expr).unwrap_err().to_string();
            assert!(error.contains(reason), "{expr:?} → {error}");
        }
        let padded = format!("{:>256}", "0\t0 * * *");
        assert!(Schedule::parse(&padded).unwrap().matches(0));
        let error = Schedule::parse(&(padded + " ")).unwrap_err();
        assert!(error.to_string().contains("256"));
    }

    #[test]
    fn previews_never_overflow_at_the_edges_of_unix_minutes() {
        let all = Schedule::parse("* * * * *").unwrap();
        for minute in [i64::MIN, -1, 0, i64::MAX - 1, i64::MAX] {
            assert!(all.matches(minute));
            assert_eq!(all.next_after(minute), minute.checked_add(1));
        }
        let january = Schedule::parse("0 0 1 1 *").unwrap();
        assert_eq!(january.next_after(i64::MAX - 1), None);
    }
}
