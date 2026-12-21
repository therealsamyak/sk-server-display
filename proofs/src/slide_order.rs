//! Slideshow navigation: the next or previous slide is the nearest available
//! slide in that direction, wrapping around.

#[path = "../../src/wallpaper/slide_order.rs"]
mod order;

#[cfg(kani)]
mod proofs {
    use super::order::adjacent_slide;

    const MAX_SLIDES: usize = 6;

    /// Steps from `from` to `to` going forward, wrapping at `len`.
    fn forward_steps(len: usize, from: usize, to: usize) -> usize {
        (to + len - from) % len
    }

    #[kani::proof]
    #[kani::unwind(8)]
    fn adjacent_slide_is_the_nearest_available() {
        let len: usize = kani::any();
        kani::assume(len <= MAX_SLIDES);
        let available: u8 = kani::any();
        let is_available = |i: usize| available & (1 << i) != 0;
        let current: Option<usize> = kani::any();
        let forward: bool = kani::any();

        let next = adjacent_slide(len, current, forward, is_available);
        let any_available = (0..len).any(is_available);
        assert_eq!(next.is_some(), any_available);
        let Some(next) = next else { return };
        assert!(next < len && is_available(next));

        let Some(current) = current.filter(|&i| i < len) else {
            // Without a current slide, forward starts at the first slide and back at the last.
            let skipped = if forward { 0..next } else { next + 1..len };
            assert!(!skipped.clone().any(is_available));
            return;
        };
        // No available slide lies strictly between the current and the result.
        let distance = if forward {
            forward_steps(len, current, next)
        } else {
            forward_steps(len, next, current)
        };
        for step in 1..len {
            let between = if forward {
                (current + step) % len
            } else {
                (current + len - step) % len
            };
            if step < distance || (distance == 0 && between != current) {
                assert!(!is_available(between));
            }
        }
    }
}
