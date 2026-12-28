//! Status styles for wallpapers that won official HoYoverse art contests:
//! the Honkai: Star Rail "Multiverse Vistas" creator competition from 2024 to
//! 2026, and the "Genshin Impact" and Honkai: Star Rail illustration contests on
//! pixiv. Each style follows one wallpaper. The palette uses colors from the
//! art, and the panels sit where the art is quiet.
//!
//! The colors and areas are fixed values, picked by hand for each wallpaper.
//! No image analysis runs at run time.

use super::{
    FAVORITE_CORNER_WIDTHS, MONO_TYPE, PaletteColors, PanelGroup, SANS_TYPE, StatusStyle,
    StyleAnchor, StylePalette, StyleTone, StyleType, corner_arrangement,
};

/// The Trailblazers walk across a star chart: navy glass at both edges, chart
/// white type, and the pink of the rabbit ears for upload.
pub const TRAILBLAZERS_ORBIT: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x232a3d,
        panel: StyleTone(0x1d2233, 0.72),
        text: [0xe8ecf5, 0xa9b3c9, 0x6c7590],
        status: [0x9fdcc0, 0xe8c87a, 0xff7d7d],
        info: 0x9ec3f0,
        send: 0xe0a3c8,
    }
    .dark()
    .with_clock(0xf4f6fb)
    .with_date(0xf2f3f7),
    kind: SANS_TYPE,
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, FAVORITE_CORNER_WIDTHS),
};

/// Cyrene draws a bow of light before a red star: plum glass at both edges
/// and the magenta of the bow.
pub const CYRENE_BOW: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x2a0f24,
        panel: StyleTone(0x260c22, 0.73),
        text: [0xf8e6f1, 0xd4a8c4, 0x8f6283],
        status: [0xa8e0c4, 0xf2c98a, 0xff7a90],
        info: 0xf1cfe6,
        send: 0xf08ac4,
    }
    .dark()
    .with_clock(0xfff4fa)
    .with_date(0x3f1f34)
    .with_receive(0xe8b6d6),
    kind: SANS_TYPE,
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, FAVORITE_CORNER_WIDTHS),
};

/// Pearl paints a stream of water for March 7th and Stelle: teal glass at the
/// left, over the dark stage, and water white type.
pub const PEARL_WATER: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x1f3442,
        panel: StyleTone(0x1a2d3a, 0.82),
        text: [0xe6f2f4, 0xa1bec3, 0x6a8891],
        status: [0x9fe0c8, 0xf0d28a, 0xff8a80],
        info: 0x8fd3e6,
        send: 0xe9a0b0,
    }
    .dark()
    .with_clock(0xf5fbfc)
    .with_date(0xe0eaec),
    kind: StyleType::serif(112.0, 4.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.27]),
};

/// Stelle among glass shards with the Stellaron Hunters: navy glass at both
/// edges and the gold of the light she holds.
pub const STELLE_SHARDS: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x25273f,
        panel: StyleTone(0x1f2238, 0.75),
        text: [0xeceaf4, 0xb4b2c6, 0x75738f],
        status: [0xa0dcc0, 0xf0cc7a, 0xff7a7a],
        info: 0xa9b8f0,
        send: 0xe9a46a,
    }
    .dark()
    .with_clock(0xfff8e6)
    .with_date(0xe9e2cf),
    kind: StyleType::sans(4.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.24, 0.24]),
};

/// Sparxie and Sparkle on a rose stage: rose glass at both edges, round
/// corners, and the pink of the stage lights.
pub const SPARXIE_STAGE: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x3d1c25,
        panel: StyleTone(0x4a1f2c, 0.72),
        text: [0xfff0f3, 0xeab9c4, 0xa8737f],
        status: [0xa8e6c8, 0xffd28a, 0xff5c5c],
        info: 0xffd0dc,
        send: 0xff7a92,
    }
    .dark()
    .with_clock(0xffffff)
    .with_date(0xf5dfe4)
    .with_receive(0xffc2d1),
    kind: StyleType::sans(8.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.24, 0.24]),
};

/// Kafka and the Stellaron Hunters over a city of fireworks: dark violet
/// glass at the right, over the far towers, and neon pink.
pub const KAFKA_CITY: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x261829,
        panel: StyleTone(0x1f1322, 0.74),
        text: [0xf5e8f2, 0xc8a9c4, 0x86688a],
        status: [0x9fe0c4, 0xf2cf8a, 0xff6f86],
        info: 0xe8a6dc,
        send: 0xff7ab8,
    }
    .dark()
    .with_clock(0xffffff)
    .with_date(0xdcc8d9)
    .with_receive(0xd9a8f0),
    kind: StyleType::sans(4.0),
    arrangement: corner_arrangement(StyleAnchor::Bottom, PanelGroup::Hosts, [0.25, 0.27]),
};

/// Aglaea, Cipher, and Tribbie rest in a sunny meadow: pale sky cards at both
/// edges, navy type, and Tribbie red for upload.
pub const AGLAEA_MEADOW: StatusStyle = StatusStyle {
    palette: StylePalette {
        ..PaletteColors {
            background: 0x9cc5f6,
            panel: StyleTone(0xf3f7fc, 0.90),
            text: [0x273347, 0x55657d, 0x93a0b3],
            status: [0x2f7d5a, 0xa86a10, 0xc0392b],
            info: 0x3a6ea8,
            send: 0xb0606a,
        }
        .light()
        .with_clock(0x273347)
        .with_date(0x394353)
    },
    kind: StyleType::serif(112.0, 4.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.24, 0.24]),
};

/// Castorice among violet ribbons and butterflies: violet glass at both edges
/// and lilac type.
pub const CASTORICE_VIOLET: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x2a1f55,
        panel: StyleTone(0x241a4a, 0.72),
        text: [0xf3eeff, 0xcbbcec, 0x8a7cb8],
        status: [0xa0e2c6, 0xf2d48e, 0xff7a96],
        info: 0xd8c8ff,
        send: 0xf0a0e0,
    }
    .dark()
    .with_receive(0xc6b0f5)
    .with_clock(0xffffff),
    kind: SANS_TYPE,
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, FAVORITE_CORNER_WIDTHS),
};

/// Cyrene rests her head among flowers in glass jars: blush cards at both
/// edges, plum type, and the violet of her book.
pub const CYRENE_FLOWERS: StatusStyle = StatusStyle {
    palette: StylePalette {
        panel_border: StyleTone(0x5a3346, 0.16),
        track: StyleTone(0x5a3346, 0.12),
        ..PaletteColors {
            background: 0xf2d7d7,
            panel: StyleTone(0xfff7f5, 0.85),
            text: [0x4a2a3a, 0x7d5869, 0xb496a3],
            status: [0x2f7d5a, 0xa86a10, 0xc0392b],
            info: 0x6a5a9c,
            send: 0xc0607a,
        }
        .light()
        .with_clock(0x321c27)
        .with_date(0x251a1f)
    },
    kind: StyleType::serif(112.0, 4.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.24, 0.24]),
};

/// Robin sings above a night city: indigo glass at the right, over the cage,
/// and the gold of the notes.
pub const ROBIN_CONCERT: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x1e1b3d,
        panel: StyleTone(0x1a1838, 0.73),
        text: [0xeeeaff, 0xb8b0d8, 0x7a7399],
        status: [0x9fdcc4, 0xf0cf86, 0xff7c8c],
        info: 0xa6b8ff,
        send: 0xd6a6f0,
    }
    .dark()
    .with_clock(0xffffff)
    .with_date(0xe3e0f0),
    kind: StyleType::serif(112.0, 4.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.27]),
};

/// Sparkle with a fox mask among red maple leaves: warm dark glass at the
/// left, over the shrine, and maple orange.
pub const SPARKLE_MAPLE: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x3a2530,
        panel: StyleTone(0x2e1d27, 0.74),
        text: [0xfbeee4, 0xe0b9a6, 0x9c7a73],
        status: [0xa6dcb8, 0xf6c06a, 0xff6a5a],
        info: 0xf6be98,
        send: 0xe38a69,
    }
    .dark()
    .with_clock(0xfff4ea)
    .with_date(0xeed8cd),
    kind: StyleType::serif(112.0, 4.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.27]),
};

/// Acheron with a red blade before a black eclipse: black glass at both
/// edges, white type, one red, square corners, and Plex Mono.
pub const ACHERON_ECLIPSE: StatusStyle = StatusStyle {
    palette: StylePalette {
        panel_border: StyleTone(0xe8e9f5, 0.20),
        ..PaletteColors {
            background: 0x161112,
            panel: StyleTone(0x120d0e, 0.78),
            text: [0xeeeff6, 0xa6a9b8, 0x676a78],
            status: [0xb8d8c8, 0xe0c890, 0xff4a55],
            info: 0xc8cce0,
            send: 0xd22a3a,
        }
        .dark()
        .with_clock(0xffffff)
        .with_date(0xdedfe5)
    },
    kind: MONO_TYPE,
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.24, 0.24]),
};

/// Silver Wolf and Kafka in a pale morning: lilac cards at the right, over
/// the bright sky, and navy type.
pub const HUNTERS_DAYLIGHT: StatusStyle = StatusStyle {
    palette: StylePalette {
        panel_border: StyleTone(0x2e3466, 0.16),
        track: StyleTone(0x2e3466, 0.12),
        ..PaletteColors {
            background: 0xe6d8e6,
            panel: StyleTone(0xfcf8fa, 0.86),
            text: [0x2a2f5e, 0x5c5f8c, 0x9a9bbb],
            status: [0x2f7d5a, 0xa86a10, 0xc0392b],
            info: 0x4a5fb0,
            send: 0xb0407a,
        }
        .light()
        .with_clock(0x111327)
        .with_date(0x1e1f2d)
    },
    kind: StyleType::sans(4.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.27]),
};

/// Lumine and Paimon rest on white linen: paper cards at the right, over the
/// empty sheet, and warm ink type.
pub const LUMINE_LINEN: StatusStyle = StatusStyle {
    palette: StylePalette {
        panel_border: StyleTone(0x3a3548, 0.16),
        track: StyleTone(0x3a3548, 0.12),
        ..PaletteColors {
            background: 0xf4efea,
            panel: StyleTone(0xfffcf8, 0.86),
            text: [0x2e2b3c, 0x645f72, 0xa7a2b0],
            status: [0x2f7d5a, 0xa86a10, 0xc0392b],
            info: 0x4a5a8a,
            send: 0xb0705a,
        }
        .light()
        .with_clock(0xf4f4f7)
        .with_date(0xf5f3f1)
    },
    kind: StyleType::serif(112.0, 4.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.27]),
};
