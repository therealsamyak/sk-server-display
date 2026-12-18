#[path = "../src/wallpaper/slide_order.rs"]
pub mod slide_order;

#[cfg_attr(test, allow(dead_code))]
#[derive(Clone, Copy, Default)]
pub struct Reading {
    pub battery: i32,
    pub charging: bool,
    pub memory: (i64, i64),
    pub disk: (i64, i64),
    pub uptime: Option<u64>,
    pub offset: i32,
}

pub fn usage(available: i64, total: i64) -> (u64, u64, f32) {
    let total = total.max(0);
    let used = total - available.clamp(0, total);
    (
        used as u64,
        total as u64,
        crate::status_format::usage_fraction(used as u64, total as u64).unwrap_or_default(),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn mobile_usage_is_bounded() {
        assert_eq!(super::usage(25, 100), (75, 100, 0.75));
        assert_eq!(super::usage(0, 0), (0, 0, 0.0));
        assert_eq!(super::usage(8, 4), (0, 4, 0.0));
        assert_eq!(super::usage(-1, 4), (4, 4, 1.0));
    }
}
