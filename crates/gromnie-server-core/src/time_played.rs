//! How long a character has been played, and how the client is told about that
//! and about when it was created.

/// How often to store the time, in seconds. That's also how much is lost if the
/// server crashes.
const SAVE_INTERVAL: f64 = 300.0;
/// The most that counts between two signs of life from a client. Anything longer
/// means that the server's clock was set, or that it slept.
pub(crate) const MAX_STEP: f64 = 300.0;

const MINUTE: u32 = 60;
const HOUR: u32 = 60 * MINUTE;
const DAY: u32 = 24 * HOUR;
/// Retail captures have up to 29 days and 26 months, but no weeks or years.
const MONTH: u32 = 30 * DAY;

/// Counts the time since a character entered the world.
#[derive(Debug, Default)]
pub(crate) struct Clock {
    /// The time when this last counted.
    seen: Option<f64>,
    /// What counts and hasn't been taken, in seconds.
    played: f64,
    /// What was counted since the last `take`.
    since_take: f64,
}

impl Clock {
    /// Count the time until `now`, or from `now` if this is the first time.
    /// Returns whether it's time to `take` it.
    pub(crate) fn advance(&mut self, now: f64) -> bool {
        if !now.is_finite() {
            return false;
        }
        let step = self.seen.replace(now).map_or(0.0, |seen| now - seen);
        // It's negative if the clock was set back.
        let step = step.clamp(0.0, MAX_STEP);
        self.played += step;
        self.since_take += step;
        self.since_take >= SAVE_INTERVAL
    }

    /// Take the whole seconds that were counted. The rest stays.
    pub(crate) fn take(&mut self) -> u32 {
        self.since_take = 0.0;
        let seconds = self.played as u32; // Saturates
        self.played -= f64::from(seconds);
        seconds
    }

    /// When what hasn't been taken began, or `now` if nothing was counted yet.
    pub(crate) fn taken_until(&self, now: f64) -> f64 {
        self.seen.map_or(now, |seen| seen - self.played)
    }

    /// Undo a `take`. This doesn't change when it's time for the next one.
    pub(crate) fn put_back(&mut self, seconds: u32) {
        self.played += f64::from(seconds);
    }
}

/// A duration as in the retail server's answer to `/age`, which leaves out
/// everything that's 0 except for the seconds.
pub(crate) fn format_age(seconds: u32) -> String {
    let units = [
        (seconds / MONTH, "mo"),
        (seconds % MONTH / DAY, "d"),
        (seconds % DAY / HOUR, "h"),
        (seconds % HOUR / MINUTE, "m"),
    ];
    let mut text = String::new();
    for (count, unit) in units {
        if count > 0 {
            text += &format!("{count}{unit} ");
        }
    }
    text + &format!("{}s", seconds % MINUTE)
}

/// The year, month and day of a time, and the seconds since that day began.
/// Returns `None` if it can't be right.
fn date(seconds_since_1970: f64) -> Option<(u64, usize, u64, u32)> {
    const YEAR_10000: f64 = 253_402_300_800.0;
    if !(1.0..YEAR_10000).contains(&seconds_since_1970) {
        return None;
    }
    let seconds = seconds_since_1970 as u64;
    let (mut days, time) = (seconds / u64::from(DAY), (seconds % u64::from(DAY)) as u32);
    let is_leap = |year: u64| {
        year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
    };
    let mut year = 1970;
    while days >= 365 + u64::from(is_leap(year)) {
        days -= 365 + u64::from(is_leap(year));
        year += 1;
    }
    let february = 28 + u64::from(is_leap(year));
    let mut month = 1;
    for length in [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30] {
        if days < length {
            break;
        }
        days -= length;
        month += 1;
    }
    Some((year, month, days + 1, time))
}

/// A time as in the retail server's answer to `/birth`, with the time zone.
/// Returns `None` if it can't be right.
pub(crate) fn format_birth(seconds_since_1970: f64) -> Option<String> {
    let (year, month, day, time) = date(seconds_since_1970)?;
    let hour = time / HOUR;
    let half = if hour < 12 { "AM" } else { "PM" };
    let hour = if hour % 12 == 0 { 12 } else { hour % 12 };
    let (minute, second) = (time % HOUR / MINUTE, time % MINUTE);
    Some(format!(
        "{month}/{day}/{year} {hour}:{minute:02}:{second:02} {half} UTC"
    ))
}

/// A day as the retail server told those who examined a character. Returns
/// `None` if it can't be right.
pub(crate) fn format_birthday(seconds_since_1970: f64) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let (year, month, day, _) = date(seconds_since_1970)?;
    let month = MONTHS.get(month - 1)?;
    Some(format!("{day:02} {month} {year}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ages_look_like_in_retail_captures() {
        for (seconds, text) in [
            (0, "0s"),
            (59, "59s"),
            (HOUR + 1, "1h 1s"),
            (HOUR + 14 * MINUTE, "1h 14m 0s"),
            (18 * DAY + 29 * MINUTE + 46, "18d 29m 46s"),
            (MONTH - 1, "29d 23h 59m 59s"),
            (
                26 * MONTH + 19 * DAY + 2 * HOUR + 58 * MINUTE + 14,
                "26mo 19d 2h 58m 14s",
            ),
        ] {
            assert_eq!(format_age(seconds), text);
        }
        assert!(format_age(u32::MAX).starts_with("1657mo "));
    }

    #[test]
    fn births_look_like_in_retail_captures() {
        for (seconds, text) in [
            (1.0, "1/1/1970 12:00:01 AM UTC"),
            (951_782_400.9, "2/29/2000 12:00:00 AM UTC"),
            (951_868_800.0, "3/1/2000 12:00:00 AM UTC"),
            (1_110_211_424.0, "3/7/2005 4:03:44 PM UTC"),
            (1_735_689_599.0, "12/31/2024 11:59:59 PM UTC"),
            (1_735_732_800.0, "1/1/2025 12:00:00 PM UTC"),
            (4_107_542_400.0, "3/1/2100 12:00:00 AM UTC"),
            (253_402_300_799.0, "12/31/9999 11:59:59 PM UTC"),
        ] {
            assert_eq!(format_birth(seconds).as_deref(), Some(text));
        }
        let wrong = [0.0, -1.0, 253_402_300_800.0, f64::NAN, f64::INFINITY];
        for seconds in wrong {
            assert_eq!(format_birth(seconds), None, "{seconds}");
        }
    }

    #[test]
    fn birthdays_look_like_in_retail_captures() {
        let day = |time: f64| format_birthday(time).unwrap();
        assert_eq!(day(1.0), "01 January 1970");
        assert_eq!(day(1_709_251_199.0), "29 February 2024");
        assert_eq!(day(1_709_251_200.0), "01 March 2024");
        assert_eq!(day(1_735_689_599.0), "31 December 2024");
        for time in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(format_birthday(time), None);
        }
    }

    #[test]
    fn a_clock_that_was_set_does_not_change_much() {
        let mut clock = Clock::default();
        clock.advance(1_000_000.0);
        clock.advance(1_000_010.0);
        clock.advance(10.0); // Set back
        assert_eq!(clock.take(), 10);
        clock.advance(20.0);
        for now in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            clock.advance(now);
        }
        clock.advance(25.0);
        assert_eq!(clock.take(), 15);
        clock.advance(1e300); // Set forward
        assert_eq!(clock.take(), MAX_STEP as u32);
        clock.advance(-1e300);
        assert_eq!(clock.take(), 0);
    }

    #[test]
    fn it_is_time_to_store_after_some_time_even_if_that_failed() {
        let mut clock = Clock::default();
        assert!(!clock.advance(0.0));
        assert!(!clock.advance(299.0));
        assert!(clock.advance(300.0));
        let taken = clock.take();
        clock.put_back(taken);
        assert!(!clock.advance(301.0), "don't try again right away");
        assert!(clock.advance(600.0));
        assert_eq!(clock.take(), 600);
        assert_eq!(clock.take(), 0);
    }

    #[test]
    fn parts_of_seconds_add_up() {
        let mut clock = Clock::default();
        let taken = (0..=40).map(|step| {
            clock.advance(f64::from(step) * 0.25);
            clock.take()
        });
        assert_eq!(taken.sum::<u32>(), 10);
    }
}
