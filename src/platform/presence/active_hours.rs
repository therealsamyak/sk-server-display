//! Active hours: the time of day when the display stays on without the camera.

use anyhow::{Context as _, ensure};
use chrono::Timelike as _;
use serde::{Deserialize, Serialize};

const MINUTES_PER_HOUR: u16 = 60;

/// Local time of day in whole minutes. Saved as text, such as `08:30`.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(try_from = "String", into = "String")]
pub struct TimeOfDay(u16);

impl TimeOfDay {
    /// Returns `None` after 23:59.
    pub(crate) const fn from_hour_minute(hour: u32, minute: u32) -> Option<Self> {
        if hour < 24 && minute < 60 {
            Some(Self(hour as u16 * MINUTES_PER_HOUR + minute as u16))
        } else {
            None
        }
    }

    pub(crate) fn hour_minute(self) -> [u32; 2] {
        [self.0 / MINUTES_PER_HOUR, self.0 % MINUTES_PER_HOUR].map(u32::from)
    }

    /// The time on the clock of this computer.
    fn now() -> Self {
        let now = chrono::Local::now();
        Self(now.hour() as u16 * MINUTES_PER_HOUR + now.minute() as u16)
    }
}

impl std::fmt::Display for TimeOfDay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [hour, minute] = self.hour_minute();
        write!(f, "{hour:02}:{minute:02}")
    }
}

impl From<TimeOfDay> for String {
    fn from(time: TimeOfDay) -> Self {
        time.to_string()
    }
}

impl TryFrom<String> for TimeOfDay {
    type Error = anyhow::Error;

    fn try_from(text: String) -> anyhow::Result<Self> {
        text.split_once(':')
            .and_then(|(hour, minute)| {
                Self::from_hour_minute(hour.parse().ok()?, minute.parse().ok()?)
            })
            .with_context(|| format!("{text:?} is not a time from 00:00 to 23:59"))
    }
}

/// Saved active hours. They apply only while camera detection is on.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct ActiveHours {
    pub enabled: bool,
    /// First minute with the display always on.
    pub start: TimeOfDay,
    /// First minute after `start` when the camera decides again. An earlier
    /// time than `start` is on the next day.
    pub end: TimeOfDay,
}

impl Default for ActiveHours {
    fn default() -> Self {
        Self {
            enabled: false,
            start: TimeOfDay(8 * MINUTES_PER_HOUR),
            end: TimeOfDay(22 * MINUTES_PER_HOUR),
        }
    }
}

impl ActiveHours {
    pub(super) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Rejects equal times, which could mean all day or never.
    pub(super) fn validate_active_hours(&self) -> anyhow::Result<()> {
        ensure!(
            self.start != self.end,
            "active hours must start and end at different times"
        );
        Ok(())
    }

    /// Whether the display must stay on now.
    pub(super) fn active_now(&self) -> bool {
        self.enabled && self.contains(TimeOfDay::now())
    }

    fn contains(&self, time: TimeOfDay) -> bool {
        if self.start <= self.end {
            (self.start..self.end).contains(&time)
        } else {
            time >= self.start || time < self.end
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ActiveHours, TimeOfDay};

    fn time(text: &str) -> TimeOfDay {
        TimeOfDay::try_from(text.to_owned()).unwrap()
    }

    #[test]
    fn active_hours_include_the_start_and_exclude_the_end() {
        for (start, end, active, inactive) in [
            ("08:00", "22:00", ["08:00", "21:59"], ["07:59", "22:00"]),
            // The end is on the next day.
            ("22:00", "06:30", ["22:00", "06:29"], ["21:59", "06:30"]),
            ("18:00", "00:00", ["18:00", "23:59"], ["00:00", "17:59"]),
            ("00:00", "00:01", ["00:00", "00:00"], ["00:01", "23:59"]),
        ] {
            let hours = ActiveHours {
                enabled: true,
                start: time(start),
                end: time(end),
            };
            for at in active {
                assert!(hours.contains(time(at)), "{at} in {start} to {end}");
            }
            for at in inactive {
                assert!(!hours.contains(time(at)), "{at} not in {start} to {end}");
            }
        }
    }

    #[test]
    fn times_round_trip_and_reject_other_text() {
        assert_eq!(time("06:05").to_string(), "06:05");
        assert_eq!(time("23:59").hour_minute(), [23, 59]);
        for text in ["24:00", "12:60", "12", "", "a:b", "-1:00"] {
            assert!(TimeOfDay::try_from(text.to_owned()).is_err(), "{text}");
        }
    }

    #[test]
    fn equal_times_are_rejected() {
        let hours = ActiveHours {
            start: time("08:00"),
            end: time("08:00"),
            enabled: true,
        };
        assert!(hours.validate_active_hours().is_err());
        ActiveHours::default().validate_active_hours().unwrap();
    }
}
