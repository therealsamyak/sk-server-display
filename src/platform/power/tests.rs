use super::{DisplaySleepRefused, IdleRequest, PresenceHold, idle_request, system_battery_reading};

#[test]
fn refused_display_sleep_shows_the_cause() {
    let error = DisplaySleepRefused(
        anyhow::anyhow!("xrandr exited with status 3")
            .context("could not count monitors with xrandr"),
    );
    assert_eq!(
        error.to_string(),
        "could not count monitors with xrandr: xrandr exited with status 3"
    );
}

#[test]
fn presence_hold_selects_the_idle_request() {
    let examples = [
        (false, PresenceHold::Off, None),
        (true, PresenceHold::Off, Some(IdleRequest::DisplayAndSystem)),
        // While the camera watches, stay awake changes nothing.
        (
            false,
            PresenceHold::Awake,
            Some(IdleRequest::DisplayAndSystem),
        ),
        (
            true,
            PresenceHold::Awake,
            Some(IdleRequest::DisplayAndSystem),
        ),
        (false, PresenceHold::Asleep, Some(IdleRequest::SystemOnly)),
        (true, PresenceHold::Asleep, Some(IdleRequest::SystemOnly)),
    ];
    for (keep_awake, hold, expected) in examples {
        assert_eq!(idle_request(keep_awake, hold), expected);
    }
}

#[test]
fn system_battery_distinguishes_power_states() {
    let examples = [
        (
            (false, true, false, Some(12.0)),
            Some(("12% on battery", true)),
        ),
        (
            (true, true, true, Some(65.0)),
            Some(("65% charging", false)),
        ),
        (
            (true, true, false, Some(100.0)),
            Some(("100% plugged in", false)),
        ),
        ((true, false, false, None), Some(("100% plugged in", false))),
        ((false, false, false, None), None),
        ((true, true, false, None), Some(("plugged in", false))),
        ((false, true, false, Some(-1.0)), Some(("on battery", true))),
        ((true, true, true, Some(255.0)), Some(("charging", false))),
    ];
    for ((ac, present, charging, percent), expected) in examples {
        let reading = system_battery_reading(ac, present, charging, percent);
        assert_eq!(
            reading.as_ref().map(|r| (r.label.as_str(), r.on_battery)),
            expected
        );
    }
}

#[test]
fn mac_ups_discharge_suppresses_ac_labels() {
    use super::battery::{BatteryPowerState::*, mac_battery_label};
    let laptop = Some((Some(87.0), Some(PluggedIn)));
    assert_eq!(mac_battery_label(laptop, true).as_deref(), Some("87%"));
    assert_eq!(
        mac_battery_label(laptop, false).as_deref(),
        Some("87% plugged in")
    );
    assert_eq!(mac_battery_label(None, true), None);
    assert_eq!(
        mac_battery_label(None, false).as_deref(),
        Some("100% plugged in")
    );
    assert_eq!(
        mac_battery_label(Some((Some(42.0), Some(OnBattery))), true).as_deref(),
        Some("42% on battery")
    );
}

#[test]
fn offline_ups_does_not_override_ac_power() {
    use super::battery::mac_ups_discharging;

    for state in ["Off Line", "AC Power"] {
        assert!(!mac_ups_discharging(Some(state)));
    }
    for state in ["Battery Power", "UPS Power"] {
        assert!(mac_ups_discharging(Some(state)));
    }
}
