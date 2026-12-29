//! Status value formatting: bytes, rates, temperatures, uptime, ages, and clock text.

use std::time::Duration;

use time::{OffsetDateTime, UtcOffset, macros::format_description};

use crate::metrics::{ClockFormat, StatusConfig, TemperatureUnit};

/// Clock format and temperature unit from the active configuration.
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

fn byte_unit(bytes: u64) -> (&'static str, f64) {
    let units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    let mut divisor = 1.;
    let mut unit = 0;
    while bytes as f64 / divisor >= KIB && unit < units.len() - 1 {
        divisor *= KIB;
        unit += 1;
    }
    (units[unit], divisor)
}

/// Formats a byte count with binary units, such as `11.2 GiB`.
pub fn format_status_bytes(bytes: u64) -> String {
    let (mut unit, mut divisor) = byte_unit(bytes);
    if (bytes as f64 / divisor).round() == KIB {
        (unit, divisor) = byte_unit((divisor * KIB) as u64);
    }
    let value = bytes as f64 / divisor;
    if divisor == 1. {
        format!("{bytes} B")
    } else if value >= 100.0 {
        format!("{value:.0} {unit}")
    } else {
        format!("{value:.1} {unit}")
    }
}

/// Fraction for a usage meter. Zero capacity means no reading.
pub(super) fn usage_fraction(used: u64, total: u64) -> Option<f32> {
    (total != 0).then(|| used.min(total) as f32 / total as f32)
}

/// Formats a used and total byte pair, such as `11.2 / 32.0 GiB`.
pub fn format_status_usage(used: u64, total: u64) -> String {
    let (unit, divisor) = byte_unit(total);
    let (used_value, total_value) = (used as f64 / divisor, total as f64 / divisor);
    format!("{used_value:.1} / {total_value:.1} {unit}")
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
    let step = match age.as_secs() {
        0..3_600 => 1,
        3_600..86_400 => 60,
        _ => 3_600,
    };
    let step = Duration::from_secs(step);
    step - Duration::from_nanos((age.as_nanos() % step.as_nanos()) as u64)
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
        let count = |count, unit| match count {
            0 => None,
            1 => Some(format!("1 {unit}")),
            _ => Some(format!("{count} {unit}s")),
        };
        let words: Vec<_> = [count(self.hours, "hour"), count(self.minutes, "minute")]
            .into_iter()
            .flatten()
            .collect();
        match (words.is_empty(), self.at_least) {
            (true, false) => "offline for less than 1 minute".into(),
            (true, true) => "offline".into(),
            (false, false) => format!("offline for {}", words.join(" ")),
            (false, true) => format!("offline for at least {}", words.join(" ")),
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
    let into_minute = Duration::from_secs(u64::from(at.second()))
        + Duration::from_nanos(u64::from(at.nanosecond()));
    Duration::from_secs(60) - into_minute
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
    fn usage_meters_distinguish_missing_capacity_from_empty_and_clamp_overflow() {
        assert_eq!(usage_fraction(0, 0), None);
        assert_eq!(usage_fraction(0, 8), Some(0.));
        assert_eq!(usage_fraction(3, 8), Some(0.375));
        assert_eq!(usage_fraction(9, 8), Some(1.));
    }

    #[test]
    fn formats_bytes_and_usage() {
        assert_eq!(format_status_bytes(1_048_575), "1.0 MiB");
        assert_eq!(format_status_bytes(512), "512 B");
        assert_eq!(format_status_bytes(12_025_908_428), "11.2 GiB");
        assert_eq!(
            format_status_usage(12_025_908_428, 34_359_738_368),
            "11.2 / 32.0 GiB"
        );
    }

    #[test]
    fn formats_rates_uptime_and_age() {
        assert_eq!(status_rate_text(None), "—");
        assert_eq!(status_rate_text(Some(38.0)), "38 B/s");
        assert_eq!(status_rate_text(Some(1_258_291.0)), "1.2 MiB/s");
        assert_eq!(format_status_uptime(3_564_000), "41d 6h");
        assert_eq!(format_status_uptime(11_520), "3h 12m");
        assert_eq!(format_status_age(Duration::from_secs(125)), "2m 5s");
        assert_eq!(format_status_age(Duration::from_secs(185_000)), "2d 3h");
    }

    #[test]
    fn age_and_clock_text_change_at_the_next_step() {
        let ms = Duration::from_millis;
        assert_eq!(status_age_text_valid_for(ms(4_250)), ms(750));
        assert_eq!(status_age_text_valid_for(ms(125_000)), ms(1_000));
        assert_eq!(status_age_text_valid_for(ms(3_630_000)), ms(30_000));
        assert_eq!(status_age_text_valid_for(ms(90_600_000)), ms(3_000_000));
        let at = datetime!(2026-11-23 22:02:11.5 UTC);
        assert_eq!(status_clock_text_valid_for(at), ms(48_500));
        let second_offset = at.to_offset(offset!(+0:00:30));
        assert_eq!(status_clock_text_valid_for(second_offset), ms(18_500));
    }

    #[test]
    fn outage_time_counts_hours_up_to_its_limit() {
        let limit = "offline for at least 99 hours 59 minutes";
        for (seconds, may_be_longer, timer, words) in [
            (59, false, "0:00", "offline for less than 1 minute"),
            (59, true, "0:00+", "offline"),
            (60, false, "0:01", "offline for 1 minute"),
            (759, false, "0:12", "offline for 12 minutes"),
            (3_600, false, "1:00", "offline for 1 hour"),
            (6_000, false, "1:40", "offline for 1 hour 40 minutes"),
            (
                6_000,
                true,
                "1:40+",
                "offline for at least 1 hour 40 minutes",
            ),
            (47_100, false, "13:05", "offline for 13 hours 5 minutes"),
            (101_100, false, "28:05", "offline for 28 hours 5 minutes"),
            (359_999, false, "99:59", "offline for 99 hours 59 minutes"),
            (360_000, false, "99:59+", limit),
            (90 * 86_400, false, "99:59+", limit),
            (90 * 86_400, true, "99:59+", limit),
        ] {
            let time = OutageTime::new(Duration::from_secs(seconds), may_be_longer);
            let more = if time.at_least { "+" } else { "" };
            assert_eq!(format!("{}:{:02}{more}", time.hours, time.minutes), timer);
            assert_eq!(time.offline_words(), words);
        }
    }

    #[test]
    fn timer_colon_shows_for_the_first_half_of_each_second() {
        let ms = Duration::from_millis;
        for (at, phase) in [
            (datetime!(2026-11-23 22:02:11 UTC), (true, ms(500))),
            (datetime!(2026-11-23 22:02:11.4 UTC), (true, ms(100))),
            (datetime!(2026-11-23 22:02:11.5 UTC), (false, ms(500))),
            (datetime!(2026-11-23 22:02:11.75 UTC), (false, ms(250))),
        ] {
            assert_eq!(timer_colon_phase(at), phase);
        }
    }

    #[test]
    fn formats_clock_in_local_offset() {
        let at = datetime!(2027-01-02 04:02:11 UTC);
        assert_eq!(
            format_status_clock(at, offset!(-8), ClockFormat::Hours24),
            "20:02"
        );
        assert_eq!(
            format_status_date(at, offset!(-8)),
            "Friday | January 1, 2027"
        );
    }

    #[test]
    fn twelve_hour_clock_handles_midnight_noon_and_afternoon() {
        for (at, text) in [
            (datetime!(2027-01-02 00:00 UTC), "12:00 AM"),
            (datetime!(2027-01-02 09:07 UTC), "9:07 AM"),
            (datetime!(2027-01-02 12:00 UTC), "12:00 PM"),
            (datetime!(2027-01-02 13:05 UTC), "1:05 PM"),
        ] {
            assert_eq!(
                format_status_clock(at, UtcOffset::UTC, ClockFormat::Hours12),
                text
            );
        }
    }

    #[test]
    fn formats_temperatures_in_the_chosen_unit() {
        assert_eq!(format_temperature(48.6, TemperatureUnit::Celsius), "49°C");
        for (celsius, text) in [(0., "32°F"), (36.6, "98°F"), (37., "99°F"), (40., "104°F")] {
            assert_eq!(
                format_temperature(celsius, TemperatureUnit::Fahrenheit),
                text
            );
        }
    }
}
