//! Camera detection and sleep settings for the Advanced page.

mod controls;
mod page;

use std::{
    collections::{HashMap, HashSet},
    num::NonZeroU32,
};

use gpui::{App, Context, Window};

use super::{StatusPicker, StatusPickerEvent, read_numeric_input, write_numeric_inputs};
use crate::platform::{
    MAX_PRESENCE_TIMEOUT_SECONDS, MIN_PRESENCE_TIMEOUT_SECONDS, PresenceSettings,
};

const SECONDS_PER_MINUTE: u32 = 60;
/// Labels and upper limits of the sleep time fields.
pub(super) const PRESENCE_TIMEOUT_FIELDS: [(&str, u32); 2] = [
    ("Minutes", MAX_PRESENCE_TIMEOUT_SECONDS / SECONDS_PER_MINUTE),
    ("Seconds", SECONDS_PER_MINUTE - 1),
];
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
    (MIN_PRESENCE_TIMEOUT_SECONDS..=MAX_PRESENCE_TIMEOUT_SECONDS)
        .contains(&total)
        .then(|| NonZeroU32::new(total))
        .flatten()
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
        self.presence
            .update(cx, |presence, cx| presence.refresh_presence_cameras(cx));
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

    fn save_presence(&mut self, settings: PresenceSettings, cx: &mut Context<Self>) {
        cx.emit(StatusPickerEvent::SavePresence { settings });
        cx.notify();
    }

    /// Turns camera detection on or off and shows the saved sleep time again.
    fn toggle_camera_detection(&mut self, window: &Window, cx: &mut Context<Self>) {
        let mut settings = self.presence.read(cx).presence_settings().clone();
        settings.enabled = !settings.enabled;
        self.save_presence(settings, cx);
        self.presence_validation = None;
        self.reset_presence_timeout(window, cx);
    }

    /// Turns the lock after display off on or off.
    fn toggle_stay_signed_in(&mut self, cx: &mut Context<Self>) {
        let mut settings = self.presence.read(cx).presence_settings().clone();
        settings.stay_signed_in = !settings.stay_signed_in;
        self.save_presence(settings, cx);
    }

    fn save_presence_timeout(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(absence_timeout_seconds) = self.read_presence_timeout(cx) else {
            self.presence_validation = Some(PRESENCE_TIMEOUT_HINT);
            cx.notify();
            return;
        };
        self.presence_validation = None;
        let settings = PresenceSettings {
            absence_timeout_seconds,
            ..self.presence.read(cx).presence_settings().clone()
        };
        self.save_presence(settings, cx);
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
        self.release_candidates = enabled;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        NonZeroU32, PresenceSettings, parse_presence_timeout, presence_camera_labels,
        presence_camera_selected, presence_timeout_parts,
    };

    #[test]
    fn timeout_fields_round_trip_and_show_five_minutes_by_default() {
        let default = PresenceSettings::default().absence_timeout_seconds.get();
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
