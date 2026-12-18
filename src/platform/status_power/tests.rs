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
            (false, true, false, 6000, 50000),
            Some(("12% on battery", true)),
        ),
        (
            (true, true, true, 32500, 50000),
            Some(("65% charging", false)),
        ),
        ((true, true, false, 4, 5), Some(("80% plugged in", false))),
        ((true, false, false, 0, 0), Some(("100% plugged in", false))),
        ((false, false, false, 0, 0), None),
        ((true, true, false, 0, 0), Some(("plugged in", false))),
        (
            (false, true, false, 1, u32::MAX),
            Some(("on battery", true)),
        ),
        ((true, true, true, u32::MAX, 2), Some(("charging", false))),
    ];
    for ((ac, present, charging, remaining, full), expected) in examples {
        let reading = windows_battery_reading(ac, present, charging, remaining, full);
        assert_eq!(
            reading.as_ref().map(|r| (r.label.as_str(), r.on_battery)),
            expected
        );
    }
}
