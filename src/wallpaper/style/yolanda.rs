use super::{
    FAVORITE_CORNER_WIDTHS, MONO_TYPE, PanelGroup, SANS_TYPE, StatusStyle, StyleAnchor,
    StylePalette, StyleTone, StyleType, corner_arrangement, solid,
};

/// Kokomi among jellyfish: navy glass rails at both dark edges.
pub(super) const YOLANDA_KOKOMI: StatusStyle = StatusStyle {
    palette: StylePalette {
        background: solid(0x060f33),
        scrim: StyleTone(0x010c2b, 0.08),
        shade: StyleTone(0x010c2b, 0.55),
        panel: StyleTone(0x0a1540, 0.76),
        panel_border: StyleTone(0x8290d0, 0.24),
        track: StyleTone(0xc2c8ea, 0.14),
        text: solid(0xe8ecff),
        muted: solid(0xa6b0dc),
        faint: solid(0x6a75a8),
        ok: solid(0x6fd6c0),
        warn: solid(0xf2c46d),
        bad: solid(0xff6b8a),
        info: solid(0x8fb4ff),
        receive: solid(0x7fc8ff),
        send: solid(0xf3b6d0),
        clock: solid(0xeef1ff),
        date: solid(0xc2c8ea),
    },
    kind: SANS_TYPE,
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, FAVORITE_CORNER_WIDTHS),
};

/// Nilou in a gold mandala: serif gold type and thin gold frames.
pub(super) const YOLANDA_NILOU: StatusStyle = StatusStyle {
    palette: StylePalette {
        background: solid(0x0e0e1d),
        scrim: StyleTone(0x030316, 0.10),
        shade: StyleTone(0x030316, 0.60),
        panel: StyleTone(0x0b0b1a, 0.72),
        panel_border: StyleTone(0xd0b99a, 0.36),
        track: StyleTone(0xd0b99a, 0.16),
        text: solid(0xf4e9d8),
        muted: solid(0xc4ab8c),
        faint: solid(0x7d6a58),
        ok: solid(0x7cc9a6),
        warn: solid(0xf0b85a),
        bad: solid(0xff6a5c),
        info: solid(0x5fb8c8),
        receive: solid(0x5fb8c8),
        send: solid(0xe8875a),
        clock: solid(0xe9c88a),
        date: solid(0xd0b99a),
    },
    kind: StyleType::serif(120.0, 2.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Others, [0.24, 0.24]),
};

/// Raiden Shogun and Ei: the clock and the hosts over the dark starfield,
/// the services over the city at the right.
pub(super) const YOLANDA_RAIDEN: StatusStyle = StatusStyle {
    palette: StylePalette {
        background: solid(0x06041e),
        scrim: StyleTone(0x06041e, 0.10),
        shade: StyleTone(0x06041e, 0.62),
        panel: StyleTone(0x15123d, 0.68),
        panel_border: StyleTone(0x8d78b1, 0.20),
        track: StyleTone(0xd4c2e7, 0.14),
        text: solid(0xf1ebff),
        muted: solid(0xb9a8dc),
        faint: solid(0x6f6296),
        ok: solid(0x8be0c0),
        warn: solid(0xf5c26b),
        bad: solid(0xff6b8b),
        info: solid(0xb48cff),
        receive: solid(0x9fb8ff),
        send: solid(0xd4a2ff),
        clock: solid(0xf1ebff),
        date: solid(0xd4c2e7),
    },
    kind: StyleType::sans(6.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.23, 0.24]),
};

/// Acheron and Black Swan: black, white, and one red. Mono type, as the
/// signature on the art.
pub(super) const YOLANDA_ACHERON: StatusStyle = StatusStyle {
    palette: StylePalette {
        background: solid(0x080304),
        scrim: StyleTone(0x000000, 0.12),
        shade: StyleTone(0x080304, 0.60),
        panel: StyleTone(0x0a0708, 0.82),
        panel_border: StyleTone(0xffffff, 0.12),
        track: StyleTone(0xffffff, 0.12),
        text: solid(0xf2f0f2),
        muted: solid(0xa09ba8),
        faint: solid(0x625c66),
        ok: solid(0xe9e8e9),
        warn: solid(0xd9a441),
        bad: solid(0xe5383b),
        info: solid(0xa09ba8),
        receive: solid(0xc9c4d0),
        send: solid(0x8f7fa8),
        clock: solid(0xffffff),
        date: solid(0xe5383b),
    },
    kind: MONO_TYPE,
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.25]),
};

/// Nahida in a flower ring: a light style. Pale cards over the flowers at
/// the left, the clock under them. Nahida and her friends stay free.
pub(super) const YOLANDA_NAHIDA: StatusStyle = StatusStyle {
    palette: StylePalette {
        background: solid(0x6ab9cc),
        scrim: StyleTone(0xffffff, 0.0),
        shade: StyleTone(0xf4fbf2, 0.30),
        panel: StyleTone(0xf4fbf2, 0.84),
        panel_border: StyleTone(0x2f5d45, 0.16),
        track: StyleTone(0x17352b, 0.12),
        text: solid(0x17352b),
        muted: solid(0x4b6b5c),
        faint: solid(0x8aa396),
        ok: solid(0x2e9b57),
        warn: solid(0xb87400),
        bad: solid(0xd0393b),
        info: solid(0x2a86b0),
        receive: solid(0x2a86b0),
        send: solid(0xc0548a),
        clock: solid(0x17402f),
        date: solid(0x17402f),
    },
    kind: SANS_TYPE,
    arrangement: corner_arrangement(
        StyleAnchor::Bottom,
        PanelGroup::Others,
        FAVORITE_CORNER_WIDTHS,
    ),
};

/// Fugue as a fox spirit at night: warm cards over the dark tails at the
/// left. The moon and its light stay free at the right.
pub(super) const YOLANDA_FUGUE: StatusStyle = StatusStyle {
    palette: StylePalette {
        background: solid(0x19141b),
        scrim: StyleTone(0x000000, 0.08),
        shade: StyleTone(0x120d12, 0.62),
        panel: StyleTone(0x1c1418, 0.72),
        panel_border: StyleTone(0xf3cca6, 0.16),
        track: StyleTone(0xf3cca6, 0.12),
        text: solid(0xfbeee2),
        muted: solid(0xc9a998),
        faint: solid(0x7e6660),
        ok: solid(0x9ccf7a),
        warn: solid(0xf3b04a),
        bad: solid(0xff6a55),
        info: solid(0xf3cca6),
        receive: solid(0xf3cca6),
        send: solid(0xe0604a),
        clock: solid(0xfbe3c6),
        date: solid(0xf3cca6),
    },
    kind: StyleType::sans(10.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.27]),
};

/// Aglaea in a cathedral: the gold window stays free in the middle. Serif
/// type and dark warm cards over the candles at both sides.
pub(super) const YOLANDA_AGLAEA: StatusStyle = StatusStyle {
    palette: StylePalette {
        background: solid(0x1a1513),
        scrim: StyleTone(0x000000, 0.06),
        shade: StyleTone(0x140f0b, 0.58),
        panel: StyleTone(0x17110c, 0.70),
        panel_border: StyleTone(0xdec8ac, 0.22),
        track: StyleTone(0xdec8ac, 0.14),
        text: solid(0xfdf7e1),
        muted: solid(0xcdb89c),
        faint: solid(0x85735e),
        ok: solid(0xb5d48a),
        warn: solid(0xf2c14e),
        bad: solid(0xff7a5c),
        info: solid(0xe8cf9a),
        receive: solid(0xf6dfa6),
        send: solid(0xb8c4d6),
        clock: solid(0xfdf3d6),
        date: solid(0xdec8ac),
    },
    kind: StyleType::serif(128.0, 4.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.24, 0.24]),
};

/// Evernight among letters: pale paper cards and dark red type, as the
/// notes on the red carpet.
pub(super) const YOLANDA_EVERNIGHT: StatusStyle = StatusStyle {
    palette: StylePalette {
        background: solid(0x898c9d),
        scrim: StyleTone(0xffffff, 0.04),
        shade: StyleTone(0x1a0909, 0.50),
        panel: StyleTone(0xf3f1f4, 0.88),
        panel_border: StyleTone(0x742a2b, 0.28),
        track: StyleTone(0x2a1418, 0.12),
        text: solid(0x2a1418),
        muted: solid(0x6b5458),
        faint: solid(0xa0939a),
        ok: solid(0x2f8f5b),
        warn: solid(0xb8720a),
        bad: solid(0xb3202e),
        info: solid(0x4a5f9a),
        receive: solid(0x4a5f9a),
        send: solid(0x8a5a9a),
        clock: solid(0xf6eef0),
        date: solid(0xf0c8cc),
    },
    kind: StyleType::serif(112.0, 2.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.24, 0.24]),
};

/// Yaoguang with peacock feathers: teal glass and gold type at the left.
pub(super) const YOLANDA_YAOGUANG: StatusStyle = StatusStyle {
    palette: StylePalette {
        background: solid(0x071b29),
        scrim: StyleTone(0x000000, 0.06),
        shade: StyleTone(0x041620, 0.62),
        panel: StyleTone(0x06212a, 0.68),
        panel_border: StyleTone(0xe5e0bc, 0.18),
        track: StyleTone(0xe5e0bc, 0.12),
        text: solid(0xeef6f0),
        muted: solid(0xa9c2bb),
        faint: solid(0x5f7c78),
        ok: solid(0x6fdcb4),
        warn: solid(0xf2c14e),
        bad: solid(0xff6f7d),
        info: solid(0x5fc4e0),
        receive: solid(0x5fc4e0),
        send: solid(0xf2b84a),
        clock: solid(0xf6e7b8),
        date: solid(0xa9c2bb),
    },
    kind: StyleType::sans(8.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.27]),
};
