use super::{
    DisplaySleepRefused, IdleRequest, PresenceHold, idle_request, windows_battery_reading,
};

#[test]
fn refused_display_sleep_stays_recognizable() {
    fn refuse() -> anyhow::Result<()> {
        Err(anyhow::anyhow!("sleep needs one display, and 2 are active"))
            .map_err(DisplaySleepRefused)?;
        Ok(())
    }
    let error = refuse().unwrap_err();
    assert!(error.is::<DisplaySleepRefused>());
    assert_eq!(
        format!("{error:#}"),
        "sleep needs one display, and 2 are active"
    );
    assert!(!anyhow::anyhow!("pmset failed").is::<DisplaySleepRefused>());
}

#[test]
fn presence_hold_selects_the_idle_request() {
    let examples = [
        (false, PresenceHold::Off, None),
        (true, PresenceHold::Off, Some(IdleRequest::DisplayAndSystem)),
        // Without stay awake, the screen lock timeout stays active.
        (false, PresenceHold::Awake, Some(IdleRequest::SystemOnly)),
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
fn windows_battery_distinguishes_power_states() {
    let examples = [
        (
            (false, true, false, Some(12)),
            Some(("12% on battery", true)),
        ),
        ((true, true, true, Some(65)), Some(("65% charging", false))),
        (
            (true, true, false, Some(100)),
            Some(("100% plugged in", false)),
        ),
        ((true, false, false, None), Some(("100% plugged in", false))),
        ((false, false, false, None), None),
        ((true, true, false, None), Some(("plugged in", false))),
        ((false, true, false, Some(-1)), Some(("on battery", true))),
        ((true, true, true, Some(255)), Some(("charging", false))),
    ];
    for ((ac, present, charging, percent), expected) in examples {
        let reading = windows_battery_reading(ac, present, charging, percent);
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
    use super::battery::{BatteryPowerState::PluggedIn, mac_battery_label, mac_ups_discharging};
    let laptop = Some((Some(87.0), Some(PluggedIn)));
    for state in ["Off Line", "AC Power"] {
        let draining = mac_ups_discharging(Some(state));
        assert_eq!(
            mac_battery_label(laptop, draining).as_deref(),
            Some("87% plugged in")
        );
        assert_eq!(
            mac_battery_label(None, draining).as_deref(),
            Some("100% plugged in")
        );
    }
    for state in ["Battery Power", "UPS Power"] {
        assert!(mac_ups_discharging(Some(state)));
    }
}
