//! Ordered navigation shared by desktop playlists and mobile portraits.

pub(crate) fn adjacent_slide(
    len: usize,
    current: Option<usize>,
    forward: bool,
    available: impl Fn(usize) -> bool,
) -> Option<usize> {
    let pivot = match (current.filter(|&i| i < len), forward) {
        (Some(i), true) => i + 1,
        (Some(i), false) => i,
        (None, true) => 0,
        (None, false) => len,
    };
    let mut order = (pivot..len).chain(0..pivot);
    if forward {
        order.find(|&i| available(i))
    } else {
        order.rfind(|&i| available(i))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_and_skips_missing_slides_in_both_directions() {
        assert_eq!(adjacent_slide(3, Some(2), true, |i| i != 0), Some(1));
        assert_eq!(adjacent_slide(3, Some(0), false, |i| i != 2), Some(1));
        assert_eq!(adjacent_slide(3, None, false, |_| true), Some(2));
        assert_eq!(adjacent_slide(3, None, true, |_| false), None);
        assert_eq!(adjacent_slide(0, None, true, |_| true), None);
    }
}
