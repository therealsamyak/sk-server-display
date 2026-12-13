use super::{DisplaySleepRefused, IdleRequest, PresenceHold, format_windows_battery, idle_request};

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
        ((0, 4, 12), Some("12% on battery")),
        ((1, 8 | 2, 65), Some("65% charging")),
        ((1, 0, 80), Some("80% plugged in")),
        ((1, 128, 255), Some("100% plugged in")),
        ((0, 128, 255), None),
        ((1, 255, 255), Some("plugged in")),
        ((255, 255, 65), Some("65%")),
        ((255, 255, 255), None),
    ];
    for ((ac_line, flags, percent), expected) in examples {
        assert_eq!(
            format_windows_battery(ac_line, flags, percent).as_deref(),
            expected
        );
    }
}
