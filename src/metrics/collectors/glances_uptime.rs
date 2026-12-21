//! Glances uptime text, without HTTP types, so the Kani proofs in `proofs/`
//! can check it.

/// Parses a Glances uptime, such as `2:35:25` or `3 days, 2:35:25`.
pub(crate) fn parse_glances_uptime(text: &str) -> Option<u64> {
    let (days, clock) = match text.split_once(", ") {
        Some((days, clock)) => (days.split_whitespace().next()?.parse::<u64>().ok()?, clock),
        None => (0, text),
    };
    let mut parts = clock.split(':');
    let mut next = || parts.next()?.trim().parse::<u64>().ok();
    let (hours, minutes, seconds) = (next()?, next()?, next()?);
    if parts.next().is_some() {
        return None;
    }
    glances_uptime_seconds(days, hours, minutes, seconds)
}

/// Total seconds of an uptime, or `None` past `u64`, such as from a garbled reply.
pub(super) fn glances_uptime_seconds(
    days: u64,
    hours: u64,
    minutes: u64,
    seconds: u64,
) -> Option<u64> {
    days.checked_mul(86_400)?
        .checked_add(hours.checked_mul(3_600)?)?
        .checked_add(minutes.checked_mul(60)?)?
        .checked_add(seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_glances_uptime_formats() {
        assert_eq!(parse_glances_uptime("2:35:25"), Some(9_325));
        assert_eq!(parse_glances_uptime("3 days, 2:35:25"), Some(268_525));
        assert_eq!(parse_glances_uptime("1 day, 0:00:01"), Some(86_401));
        assert_eq!(parse_glances_uptime(""), None);
        // Found by the Kani uptime proof: a huge day count used to overflow.
        assert_eq!(parse_glances_uptime("999999999999999 days, 0:00:00"), None);
        assert_eq!(
            parse_glances_uptime("0:00:18446744073709551615"),
            Some(u64::MAX)
        );
    }
}
