//! Glances uptime text, without HTTP types, so the Kani proofs in `proofs/`
//! can check it.

/// Parses a Glances uptime, such as `2:35:25` or `3 days, 2:35:25`.
pub(crate) fn parse_glances_uptime(text: &str) -> Option<u64> {
    let (days, clock) = match text.split_once(", ") {
        Some((days, clock)) => (days.split_whitespace().next()?.parse::<u64>().ok()?, clock),
        None => (0, text),
    };
    let mut parts = clock.split(':').map(str::trim);
    let (hours, minutes, mut seconds) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    // Glances SNMP uptimes can end in a fraction of a second, which is dropped.
    if let Some((whole, fraction)) = seconds.split_once('.') {
        if fraction.is_empty() || !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        seconds = whole;
    }
    let number = |part: &str| part.parse::<u64>().ok();
    glances_uptime_seconds(days, number(hours)?, number(minutes)?, number(seconds)?)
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
        assert_eq!(parse_glances_uptime("2:35:25.120000"), Some(9_325));
        assert_eq!(
            parse_glances_uptime("3 days, 2:35:25.120000"),
            Some(268_525)
        );
        for malformed in ["2:35:25.", "2:35:25.12x", "2:35:25.1.2", "2:35.5:25"] {
            assert_eq!(parse_glances_uptime(malformed), None, "{malformed}");
        }
        // Found by the Kani uptime proof: a huge day count used to overflow.
        assert_eq!(parse_glances_uptime("999999999999999 days, 0:00:00"), None);
        assert_eq!(
            parse_glances_uptime("0:00:18446744073709551615"),
            Some(u64::MAX)
        );
    }
}
