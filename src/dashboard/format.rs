//! Status value formatting: bytes, rates, temperatures, uptime, ages, and clock text.

use std::time::Duration;

use time::{OffsetDateTime, UtcOffset, macros::format_description};

use crate::config::{ClockFormat, StatusConfig, TemperatureUnit};

#[derive(Clone, Copy)]
pub struct DisplayFormats {
    pub clock: ClockFormat,
    pub temperature: TemperatureUnit,
}

impl gpui::Global for DisplayFormats {}

impl From<&StatusConfig> for DisplayFormats {
    fn from(config: &StatusConfig) -> Self {
        Self {
            clock: config.clock_format,
            temperature: config.temperature_unit,
        }
    }
}

const KIB: f64 = 1024.0;

/// Largest unit in which the count shows at least 1, and its size.
fn byte_unit(bytes: u64) -> (&'static str, f64) {
    let mut size = 1.;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB", "PiB"] {
        if (bytes as f64 / size).round() < KIB {
            return (unit, size);
        }
        size *= KIB;
    }
    ("EiB", size)
}

/// Formats a byte count with binary units, such as `11.2 GiB`.
pub fn format_status_bytes(bytes: u64) -> String {
    let (unit, size) = byte_unit(bytes);
    let value = bytes as f64 / size;
    let digits = usize::from(size > 1. && value < 100.);
    format!("{value:.digits$} {unit}")
}

/// Fraction for a usage meter. Zero capacity means no reading.
pub(super) fn usage_fraction(used: u64, total: u64) -> Option<f32> {
    (total != 0).then(|| used.min(total) as f32 / total as f32)
}

/// Formats a used and total byte pair, such as `11.2 / 32.0 GiB`.
pub fn format_status_usage(used: u64, total: u64) -> String {
    let (unit, size) = byte_unit(total);
    let (used, total) = (used as f64 / size, total as f64 / size);
    format!("{used:.1} / {total:.1} {unit}")
}

/// Formats a transfer rate, or shows a dash when the reading is missing.
pub(super) fn status_rate_text(rate: Option<f64>) -> String {
    rate.map_or_else(
        || "—".into(),
        |rate| format!("{}/s", format_status_bytes(rate.max(0.0).round() as u64)),
    )
}

/// Formats a rounded percentage, or shows a dash when the reading is missing.
pub(super) fn status_percent_text(percent: Option<f32>) -> String {
    percent.map_or_else(|| "—".into(), |percent| format!("{percent:.0}%"))
}

/// Formats a Celsius reading in the chosen unit, such as `40°C` or `104°F`.
pub(super) fn format_temperature(celsius: f32, unit: TemperatureUnit) -> String {
    match unit {
        TemperatureUnit::Celsius => format!("{celsius:.0}°C"),
        TemperatureUnit::Fahrenheit => format!("{:.0}°F", celsius * 1.8 + 32.),
    }
}

/// Formats an uptime, such as `41d 6h` or `3h 12m`.
pub fn format_status_uptime(seconds: u64) -> String {
    let days = seconds / 86_400;
    let hours = (seconds % 86_400) / 3_600;
    let minutes = (seconds % 3_600) / 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m")
    }
}

/// Formats a data age, such as `4s`, `2m 5s`, or `3h 10m`.
pub fn format_status_age(age: Duration) -> String {
    let seconds = age.as_secs();
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3_600 {
        format!("{}m {}s", seconds / 60, seconds % 60)
    } else {
        format_status_uptime(seconds)
    }
}

/// Time until the text of [`format_status_age`] changes, as the age grows.
pub fn status_age_text_valid_for(age: Duration) -> Duration {
    let step = if age.as_secs() < 3_600 { 1 } else { 60 };
    Duration::from_secs(step - age.as_secs() % step)
        - Duration::from_nanos(age.subsec_nanos().into())
}

/// Longest time that an outage timer shows: `99:59`.
const OUTAGE_TIMER_LIMIT_MINUTES: u64 = 99 * 60 + 59;

/// Length of a service outage, as its timer shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutageTime {
    pub hours: u64,
    pub minutes: u64,
    /// The outage can be longer than the time shown.
    pub at_least: bool,
}

impl OutageTime {
    /// The timer stays at its limit for a longer outage.
    pub fn new(length: Duration, may_be_longer: bool) -> Self {
        let minutes = length.as_secs() / 60;
        let shown = minutes.min(OUTAGE_TIMER_LIMIT_MINUTES);
        Self {
            hours: shown / 60,
            minutes: shown % 60,
            at_least: may_be_longer || minutes > shown,
        }
    }

    /// Accessible text, such as `offline for 1 hour 40 minutes`.
    pub fn offline_words(self) -> String {
        let words: Vec<_> = [(self.hours, "hour"), (self.minutes, "minute")]
            .into_iter()
            .filter(|(count, _)| *count > 0)
            .map(|(count, unit)| format!("{count} {unit}{}", if count == 1 { "" } else { "s" }))
            .collect();
        let words = words.join(" ");
        match (words.is_empty(), self.at_least) {
            (true, false) => "offline for less than 1 minute".into(),
            (true, true) => "offline".into(),
            (false, false) => format!("offline for {words}"),
            (false, true) => format!("offline for at least {words}"),
        }
    }
}

/// Whether the colon of a running timer shows at `at`, and the time until it
/// changes: half a second on, then half a second off. The wall clock sets the
/// phase, so all timers blink together.
pub fn timer_colon_phase(at: OffsetDateTime) -> (bool, Duration) {
    const HALF: u32 = 500_000_000;
    let into_second = at.nanosecond();
    let left = HALF - into_second % HALF;
    (into_second < HALF, Duration::from_nanos(left.into()))
}

/// Time until the text of [`format_status_clock`] changes: the time to the
/// next minute.
pub fn status_clock_text_valid_for(at: OffsetDateTime) -> Duration {
    Duration::from_secs(60) - Duration::new(at.second().into(), at.nanosecond())
}

/// Formats a wall-clock time in the local offset, such as `14:02` or `2:02 PM`.
pub fn format_status_clock(at: OffsetDateTime, offset: UtcOffset, clock: ClockFormat) -> String {
    let at = at.to_offset(offset);
    match clock {
        ClockFormat::Hours24 => at.format(format_description!("[hour]:[minute]")),
        ClockFormat::Hours12 => at.format(format_description!(
            "[hour repr:12 padding:none]:[minute] [period]"
        )),
    }
    .unwrap_or_default()
}

/// Formats the local date, such as `Monday | November 23, 2026`.
pub fn format_status_date(at: OffsetDateTime, offset: UtcOffset) -> String {
    at.to_offset(offset)
        .format(format_description!(
            "[weekday] | [month repr:long] [day padding:none], [year]"
        ))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::{datetime, offset};

    #[test]
    fn values_have_short_units() {
        for (text, expected) in [
            (format_status_bytes(1_048_575), "1.0 MiB"),
            (format_status_bytes(512), "512 B"),
            (format_status_bytes(12_025_908_428), "11.2 GiB"),
            (format_status_bytes(900 << 30), "900 GiB"),
            (
                format_status_usage(12_025_908_428, 34_359_738_368),
                "11.2 / 32.0 GiB",
            ),
            (status_rate_text(None), "—"),
            (status_rate_text(Some(38.0)), "38 B/s"),
            (status_rate_text(Some(1_258_291.0)), "1.2 MiB/s"),
            (format_status_uptime(3_564_000), "41d 6h"),
            (format_status_uptime(11_520), "3h 12m"),
            (format_status_age(Duration::from_secs(125)), "2m 5s"),
            (format_status_age(Duration::from_secs(185_000)), "2d 3h"),
            (format_temperature(48.6, TemperatureUnit::Celsius), "49°C"),
            (format_temperature(0., TemperatureUnit::Fahrenheit), "32°F"),
            (format_temperature(37., TemperatureUnit::Fahrenheit), "99°F"),
        ] {
            assert_eq!(text, expected);
        }
        for (used, total, fraction) in [(0, 0, None), (0, 8, Some(0.)), (9, 8, Some(1.))] {
            assert_eq!(usage_fraction(used, total), fraction);
        }
    }

    #[test]
    fn time_texts_change_at_the_next_step() {
        let ms = Duration::from_millis;
        for (age, valid_for) in [(4_250, 750), (125_000, 1_000), (3_630_000, 30_000)] {
            assert_eq!(status_age_text_valid_for(ms(age)), ms(valid_for));
        }
        let at = datetime!(2026-11-23 22:02:11.5 UTC);
        assert_eq!(status_clock_text_valid_for(at), ms(48_500));
        let second_offset = at.to_offset(offset!(+0:00:30));
        assert_eq!(status_clock_text_valid_for(second_offset), ms(18_500));
        for (nanosecond, phase) in [
            (0, (true, ms(500))),
            (400_000_000, (true, ms(100))),
            (500_000_000, (false, ms(500))),
            (750_000_000, (false, ms(250))),
        ] {
            let at = at.replace_nanosecond(nanosecond).unwrap();
            assert_eq!(timer_colon_phase(at), phase);
        }
    }

    #[test]
    fn outage_time_counts_hours_up_to_its_limit() {
        let limit = "offline for at least 99 hours 59 minutes";
        for (seconds, may_be_longer, timer, words) in [
            (59, false, "0:00", "offline for less than 1 minute"),
            (59, true, "0:00+", "offline"),
            (60, false, "0:01", "offline for 1 minute"),
            (3_600, false, "1:00", "offline for 1 hour"),
            (
                6_000,
                true,
                "1:40+",
                "offline for at least 1 hour 40 minutes",
            ),
            (359_999, false, "99:59", "offline for 99 hours 59 minutes"),
            (360_000, false, "99:59+", limit),
        ] {
            let time = OutageTime::new(Duration::from_secs(seconds), may_be_longer);
            let more = if time.at_least { "+" } else { "" };
            assert_eq!(format!("{}:{:02}{more}", time.hours, time.minutes), timer);
            assert_eq!(time.offline_words(), words);
        }
    }

    #[test]
    fn clock_and_date_use_the_local_offset() {
        for (at, clock, text) in [
            (
                datetime!(2027-01-02 04:02 UTC),
                ClockFormat::Hours24,
                "20:02",
            ),
            (
                datetime!(2027-01-02 08:00 UTC),
                ClockFormat::Hours12,
                "12:00 AM",
            ),
            (
                datetime!(2027-01-02 17:07 UTC),
                ClockFormat::Hours12,
                "9:07 AM",
            ),
            (
                datetime!(2027-01-02 20:00 UTC),
                ClockFormat::Hours12,
                "12:00 PM",
            ),
            (
                datetime!(2027-01-02 21:05 UTC),
                ClockFormat::Hours12,
                "1:05 PM",
            ),
        ] {
            assert_eq!(format_status_clock(at, offset!(-8), clock), text);
        }
        let date = format_status_date(datetime!(2027-01-02 04:02 UTC), offset!(-8));
        assert_eq!(date, "Friday | January 1, 2027");
    }
}
