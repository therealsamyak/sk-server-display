//! Camera detection and sleep settings for the Advanced page.

mod controls;
mod page;

use std::{
    collections::{HashMap, HashSet},
    num::NonZeroU32,
};

use gpui::{App, Context, Window};

use super::{StatusPicker, StatusPickerEvent, read_numeric_input, write_numeric_inputs};
use crate::{
    config::{
        ActiveHours, CameraSleepConfig, MAX_ABSENCE_TIMEOUT_SECONDS, MIN_ABSENCE_TIMEOUT_SECONDS,
    },
    platform::TimeOfDay,
};

const SECONDS_PER_MINUTE: u32 = 60;
/// Labels and upper limits of the sleep time fields.
pub(super) const PRESENCE_TIMEOUT_FIELDS: [(&str, u32); 2] = [
    ("Minutes", MAX_ABSENCE_TIMEOUT_SECONDS / SECONDS_PER_MINUTE),
    ("Seconds", SECONDS_PER_MINUTE - 1),
];
/// Labels and upper limits of the active hours fields.
pub(super) const ACTIVE_HOURS_FIELDS: [(&str, u32); 4] = [
    ("Start hour", 23),
    ("Start minute", 59),
    ("End hour", 23),
    ("End minute", 59),
];
const ACTIVE_HOURS_HINT: &str =
    "Use hours 0–23 and minutes 0–59. The start and the end must differ.";
const PRESENCE_TIMEOUT_HINT: &str = "Enter 10 seconds to 24 hours. Use 0–59 seconds.";

fn presence_timeout_parts(seconds: u32) -> [u32; 2] {
    [seconds / SECONDS_PER_MINUTE, seconds % SECONDS_PER_MINUTE]
}

/// Reads the minutes and seconds fields. Empty fields count as zero.
fn parse_presence_timeout(minutes: &str, seconds: &str) -> Option<NonZeroU32> {
    let (minutes, seconds) = (read_numeric_input(minutes)?, read_numeric_input(seconds)?);
    if seconds >= SECONDS_PER_MINUTE {
        return None;
    }
    let total = minutes
        .checked_mul(SECONDS_PER_MINUTE)?
        .checked_add(seconds)?;
    (MIN_ABSENCE_TIMEOUT_SECONDS..=MAX_ABSENCE_TIMEOUT_SECONDS)
        .contains(&total)
        .then(|| NonZeroU32::new(total))
        .flatten()
}

/// Reads the start and end fields. Empty fields count as zero.
fn parse_active_hours(fields: [&str; 4]) -> Option<(TimeOfDay, TimeOfDay)> {
    let [start_hour, start_minute, end_hour, end_minute] = fields.map(read_numeric_input);
    let start = TimeOfDay::from_hour_minute(start_hour?, start_minute?)?;
    let end = TimeOfDay::from_hour_minute(end_hour?, end_minute?)?;
    (start != end).then_some((start, end))
}

/// Camera button labels. Cameras with the same name get a number, such as `Webcam (2)`.
fn presence_camera_labels(names: &[&str]) -> Vec<String> {
    let reserved: HashSet<_> = names.iter().copied().collect();
    let mut suffixes = HashMap::new();
    names
        .iter()
        .map(|&name| {
            let suffix = suffixes.entry(name).or_insert(1);
            if *suffix == 1 {
                *suffix = 2;
                return name.to_owned();
            }
            loop {
                let label = format!("{name} ({suffix})");
                *suffix += 1;
                if !reserved.contains(label.as_str()) {
                    break label;
                }
            }
        })
        .collect()
}

/// True for the camera the worker opens: the saved camera, or the first camera.
fn presence_camera_selected(saved: Option<&str>, index: usize, id: &str) -> bool {
    saved.map_or(index == 0, |saved| saved == id)
}

impl StatusPicker {
    /// Shows the saved sleep time and lists the cameras again.
    pub(super) fn open_advanced_page(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.presence_validation = None;
        self.reset_presence_timeout(window, cx);
        self.active_hours_validation = None;
        self.reset_active_hours(window, cx);
        self.presence
            .update(cx, |presence, cx| presence.refresh_presence_cameras(cx));
    }

    /// Shows a sleep time or active hours that changed in the file.
    pub(super) fn show_changed_camera_sleep(
        &mut self,
        old: &CameraSleepConfig,
        new: &CameraSleepConfig,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if new.absence_timeout_seconds != old.absence_timeout_seconds {
            self.presence_validation = None;
            self.reset_presence_timeout(window, cx);
        }
        if new.active_hours != old.active_hours {
            self.active_hours_validation = None;
            self.reset_active_hours(window, cx);
        }
    }

    fn reset_presence_timeout(&self, window: &Window, cx: &mut Context<Self>) {
        let seconds = self
            .presence
            .read(cx)
            .presence_settings()
            .absence_timeout_seconds;
        self.show_presence_timeout(seconds, window, cx);
    }

    fn show_presence_timeout(&self, seconds: NonZeroU32, window: &Window, cx: &mut Context<Self>) {
        write_numeric_inputs(
            &self.presence_timeout,
            presence_timeout_parts(seconds.get()),
            window,
            cx,
        );
    }

    fn read_presence_timeout(&self, cx: &App) -> Option<NonZeroU32> {
        let [minutes, seconds] = self
            .presence_timeout
            .each_ref()
            .map(|field| field.read(cx).picker_input_text());
        parse_presence_timeout(minutes, seconds)
    }

    /// Asks the dashboard to save and apply a camera sleep change.
    fn change_camera_sleep(
        &mut self,
        change: impl Fn(&mut CameraSleepConfig) + 'static,
        cx: &mut Context<Self>,
    ) {
        cx.emit(StatusPickerEvent::ChangeCameraSleep(Box::new(change)));
        cx.notify();
    }

    /// Turns camera detection on or off and shows the saved sleep time again.
    fn toggle_camera_detection(&mut self, window: &Window, cx: &mut Context<Self>) {
        let enabled = !self.presence.read(cx).presence_settings().enabled;
        self.change_camera_sleep(move |settings| settings.enabled = enabled, cx);
        self.presence_validation = None;
        self.reset_presence_timeout(window, cx);
    }

    fn reset_active_hours(&self, window: &Window, cx: &mut Context<Self>) {
        let hours = self.presence.read(cx).last_active_hours();
        self.show_active_hours(hours, window, cx);
    }

    fn show_active_hours(&self, hours: ActiveHours, window: &Window, cx: &mut Context<Self>) {
        let [start_hour, start_minute] = hours.start.hour_minute();
        let [end_hour, end_minute] = hours.end.hour_minute();
        let values = [start_hour, start_minute, end_hour, end_minute];
        write_numeric_inputs(&self.active_hours, values, window, cx);
    }

    /// Turns active hours on or off and shows the saved hours again.
    fn toggle_active_hours(&mut self, window: &Window, cx: &mut Context<Self>) {
        let presence = self.presence.read(cx);
        let hours = match presence.presence_settings().active_hours {
            Some(_) => None,
            None => Some(presence.last_active_hours()),
        };
        self.change_camera_sleep(move |settings| settings.active_hours = hours, cx);
        self.active_hours_validation = None;
        self.reset_active_hours(window, cx);
    }

    fn save_active_hours(&mut self, window: &Window, cx: &mut Context<Self>) {
        let fields = self
            .active_hours
            .each_ref()
            .map(|field| field.read(cx).picker_input_text());
        let Some((start, end)) = parse_active_hours(fields) else {
            self.active_hours_validation = Some(ACTIVE_HOURS_HINT);
            cx.notify();
            return;
        };
        self.active_hours_validation = None;
        let hours = ActiveHours { start, end };
        self.change_camera_sleep(move |settings| settings.active_hours = Some(hours), cx);
        // The status view applies the saved settings later, so show the new hours directly.
        self.show_active_hours(hours, window, cx);
    }

    /// Turns the lock after display off on or off.
    fn toggle_stay_signed_in(&mut self, cx: &mut Context<Self>) {
        let stay_signed_in = !self.presence.read(cx).presence_settings().stay_signed_in;
        self.change_camera_sleep(move |settings| settings.stay_signed_in = stay_signed_in, cx);
    }

    fn save_presence_timeout(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(absence_timeout_seconds) = self.read_presence_timeout(cx) else {
            self.presence_validation = Some(PRESENCE_TIMEOUT_HINT);
            cx.notify();
            return;
        };
        self.presence_validation = None;
        self.change_camera_sleep(
            move |settings| settings.absence_timeout_seconds = absence_timeout_seconds,
            cx,
        );
        // The status view applies the saved settings later, so show the new time directly.
        self.show_presence_timeout(absence_timeout_seconds, window, cx);
    }

    /// Shows the saved app icon choice after a failed save.
    pub fn show_app_icon_hidden(&mut self, hidden: bool, cx: &mut Context<Self>) {
        self.app_icon_hidden = hidden;
        cx.notify();
    }

    /// Shows the saved release candidate choice after a failed save.
    pub fn show_release_candidates(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.updates.release_candidates = enabled;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CameraSleepConfig, NonZeroU32, parse_active_hours, parse_presence_timeout,
        presence_camera_labels, presence_camera_selected, presence_timeout_parts,
    };

    #[test]
    fn timeout_fields_round_trip_and_show_five_minutes_by_default() {
        let default = CameraSleepConfig::default().absence_timeout_seconds.get();
        assert_eq!(presence_timeout_parts(default), [5, 0]);
        assert_eq!(presence_timeout_parts(95), [1, 35]);
        assert_eq!(
            parse_presence_timeout("1", "35").map(NonZeroU32::get),
            Some(95)
        );
        assert_eq!(
            parse_presence_timeout("", "10").map(NonZeroU32::get),
            Some(10)
        );
        assert_eq!(
            parse_presence_timeout("1440", "").map(NonZeroU32::get),
            Some(86_400)
        );
    }

    #[test]
    fn active_hours_fields_accept_a_day_and_reject_equal_times() {
        let (start, end) = parse_active_hours(["22", "", "6", "30"]).unwrap();
        assert_eq!(
            (start.to_string(), end.to_string()),
            ("22:00".into(), "06:30".into())
        );
        for fields in [
            ["8", "0", "8", "0"],
            ["24", "0", "8", "0"],
            ["8", "60", "9", "0"],
            ["x", "0", "9", "0"],
        ] {
            assert!(parse_active_hours(fields).is_none(), "{fields:?}");
        }
    }

    #[test]
    fn camera_labels_number_repeated_names() {
        assert_eq!(
            presence_camera_labels(&["Webcam", "Front", "Webcam"]),
            ["Webcam", "Front", "Webcam (2)"]
        );
    }

    #[test]
    fn camera_labels_reserve_literal_suffixes() {
        assert_eq!(
            presence_camera_labels(&["Webcam", "Webcam", "Webcam (2)", "Webcam", "Webcam (2)"]),
            [
                "Webcam",
                "Webcam (3)",
                "Webcam (2)",
                "Webcam (4)",
                "Webcam (2) (2)"
            ]
        );
    }

    #[test]
    fn first_camera_is_selected_until_the_user_chooses_one() {
        assert!(presence_camera_selected(None, 0, "front"));
        assert!(!presence_camera_selected(None, 1, "usb"));
        assert!(presence_camera_selected(Some("usb"), 1, "usb"));
        assert!(!presence_camera_selected(Some("usb"), 0, "front"));
        // A missing saved camera selects no button.
        assert!(!presence_camera_selected(Some("gone"), 0, "front"));
    }

    #[test]
    fn timeout_fields_reject_out_of_range_values() {
        for (minutes, seconds) in [("0", "9"), ("", ""), ("1", "60"), ("1440", "1"), ("x", "0")] {
            assert_eq!(
                parse_presence_timeout(minutes, seconds),
                None,
                "{minutes}:{seconds}"
            );
        }
    }
}
