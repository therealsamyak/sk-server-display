//! Glances uptime from the server: any numbers in the text give a total or
//! `None`, never an overflow.

#[path = "../../src/metrics/collectors/glances_uptime.rs"]
mod uptime;

#[cfg(kani)]
mod proofs {
    use super::uptime::glances_uptime_seconds;

    #[kani::proof]
    fn uptime_total_never_overflows() {
        let (days, hours, minutes, seconds) = kani::any();
        let total = glances_uptime_seconds(days, hours, minutes, seconds);
        let exact = u128::from(days) * 86_400
            + u128::from(hours) * 3_600
            + u128::from(minutes) * 60
            + u128::from(seconds);
        assert_eq!(
            total.map(u128::from),
            (exact <= u128::from(u64::MAX)).then_some(exact)
        );
    }
}
