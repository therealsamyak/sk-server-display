use super::*;

#[test]
fn history_bars_stay_in_narrow_canvases_and_keep_the_newest_slot() {
    let bars = [(0.0, gpui::white()), (1.5, gpui::white())];
    for (origin, scale, rising) in [(0.0, 1.0, true), (0.2, 1.25, false)] {
        let canvas = Bounds::new(point(px(origin), px(origin)), size(px(100.), px(6.)));
        let bounds: Vec<_> = history_bar_bounds(canvas, px(2.), &bars, rising, scale)
            .unwrap()
            .map(|(bounds, _)| bounds)
            .collect();
        let right = (f32::from(canvas.right()) * scale).floor() / scale;
        assert_eq!(bounds[1].right(), px(right));
        assert!(bounds[0].origin.x > px(95.));
        for bar in bounds {
            assert!(bar.origin.y >= canvas.origin.y);
            assert!(bar.bottom() <= canvas.bottom());
            assert!(bar.size.width >= px(1.0 / scale));
        }
    }

    // Edges on device pixels 3 and 236 at scale 1.25.
    let aligned = Bounds::new(point(px(3. / 1.25), px(0.)), size(px(233. / 1.25), px(8.)));
    let newest = history_bar_bounds(aligned, px(2.), &bars, true, 1.25)
        .unwrap()
        .last()
        .unwrap()
        .0;
    assert_eq!((f32::from(newest.right()) * 1.25).round(), 236.);

    let too_short = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(0.5)));
    assert!(history_bar_bounds(too_short, px(2.), &bars, true, 1.).is_none());
}

#[test]
fn cpu_scale_handles_idle_short_spiky_sustained_and_overfull_histories() {
    let saturated = [95.0; HOST_HISTORY_SAMPLES];
    let overfull = VecDeque::from_iter(
        [f32::NAN]
            .into_iter()
            .chain([15.0; HOST_HISTORY_SAMPLES])
            .chain([100.0; HOST_HISTORY_SAMPLES]),
    );
    assert_eq!(cpu_history_scale(&overfull), 20.0);

    for (label, samples, expected) in [
        ("empty", &[][..], 10.0),
        ("idle", &[0.0, -1.0, f32::NAN, f32::INFINITY][..], 10.0),
        ("short", &[2.0, 23.0, 5.0][..], 30.0),
        (
            "isolated spike",
            &[2.0, 4.0, 6.0, 2.0, 3.0, 100.0, 5.0, 7.0, 4.0, 3.0][..],
            10.0,
        ),
        ("sustained", &saturated[..], 100.0),
        ("above 100 percent", &[105.0][..], 100.0),
    ] {
        let samples = VecDeque::from(samples.to_vec());
        assert!(
            (cpu_history_scale(&samples) - expected).abs() < f32::EPSILON,
            "{label}"
        );
    }
}

#[test]
fn network_scale_keeps_idle_history_on_a_valid_axis() {
    let history = HostHistory {
        network_receive_rate: VecDeque::from([f64::NAN, 97.0]),
        network_send_rate: VecDeque::from([f64::INFINITY, 1000.0]),
        ..HostHistory::default()
    };
    assert!((network_history_scale(&history) - 4096.0).abs() < f64::EPSILON);
}

#[test]
fn network_scale_includes_the_peak_from_either_direction() {
    let mut history = HostHistory {
        network_receive_rate: VecDeque::from([4_000.0]),
        network_send_rate: VecDeque::from([17_000.0]),
        ..HostHistory::default()
    };
    assert!((network_history_scale(&history) - 32768.0).abs() < f64::EPSILON);
    std::mem::swap(
        &mut history.network_receive_rate,
        &mut history.network_send_rate,
    );
    assert!((network_history_scale(&history) - 32768.0).abs() < f64::EPSILON);
}
