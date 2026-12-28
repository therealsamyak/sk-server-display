//! Status styles for wallpapers by artists from official HoYoverse art
//! contests and HoYoFair on pixiv. Each style follows one wallpaper. The palette uses
//! colors from the art, and the panels sit where the art is quiet.
//!
//! The colors and areas are fixed values, picked by hand for each wallpaper.
//! No image analysis runs at run time.

use super::{
    FAVORITE_CORNER_WIDTHS, MONO_TYPE, PaletteColors, PanelGroup, SANS_TYPE, StatusStyle,
    StyleAnchor, StyleTone, StyleType, corner_arrangement,
};

/// Furina in a balloon over misty Fontaine: pale mist cards at the right, teal
/// type, and the red of the balloon for upload.
pub const FURINA_BALLOON: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0xcfd9d7,
        panel: StyleTone(0xeef3f1, 0.90),
        text: [0x24323a, 0x566a6e, 0x97a6a8],
        status: [0x2f7d5a, 0xa86a10, 0xc0392b],
        info: 0x3d7f8c,
        send: 0xc0524a,
    }
    .light()
    .with_clock(0x253237)
    .with_date(0x252d2f),
    kind: StyleType::serif(112.0, 4.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.27]),
};

/// Rosaria in flooded ruins: slate glass at both dark edges, the blue glow of
/// the glyph, and the red of her sash.
pub const ROSARIA_RUINS: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x1f2528,
        panel: StyleTone(0x151b1e, 0.72),
        text: [0xe6edf2, 0xa2adb6, 0x5f6a72],
        status: [0x8fd0b0, 0xe8c06a, 0xff6b62],
        info: 0x7fc4e8,
        send: 0xe06a62,
    }
    .dark()
    .with_clock(0xe6edf2)
    .with_date(0xf2f4f5),
    kind: StyleType::sans(4.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.24, 0.24]),
};

/// Lumine in a sunlit cathedral: warm umber glass between the pillars, gold
/// type, and a serif clock.
pub const LUMINE_CATHEDRAL: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x3a302b,
        panel: StyleTone(0x2a221e, 0.75),
        text: [0xfbf5ea, 0xdcc8b0, 0x8f8072],
        status: [0xa6d6a0, 0xf2c46d, 0xff7a6a],
        info: 0xe8c77a,
        send: 0xf0a070,
    }
    .dark()
    .with_clock(0x2c220d)
    .with_date(0x2c230d),
    kind: StyleType::serif(112.0, 2.0),
    arrangement: corner_arrangement(StyleAnchor::Bottom, PanelGroup::Hosts, [0.24, 0.24]),
};

/// Ayaka in a moonlit room: ink glass in the dark at both edges, blue from the
/// butterflies, and red from her ribbons.
pub const AYAKA_MOONLIT: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x0e131e,
        panel: StyleTone(0x0b111c, 0.72),
        text: [0xe9eef7, 0xa8b4c8, 0x5d6a80],
        status: [0x8fd6b8, 0xf0c46a, 0xff6b78],
        info: 0x7fb0e8,
        send: 0xd65a6a,
    }
    .dark()
    .with_clock(0xe9eef7)
    .with_date(0xe2e6ed),
    kind: StyleType::serif(112.0, 4.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.24, 0.25]),
};

/// Keqing in a wedding dress: lilac cards over the bright sky at the left, violet
/// type.
pub const KEQING_WEDDING: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0xbbcae5,
        panel: StyleTone(0xf7f5fb, 0.84),
        text: [0x2a2347, 0x5f5689, 0xa6a0c4],
        status: [0x2f8a5a, 0xa86a10, 0xc0394b],
        info: 0x6d5cc0,
        send: 0x3f8fc0,
    }
    .light()
    .with_clock(0x2b2250)
    .with_date(0x232033),
    kind: StyleType::sans(14.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.27]),
};

/// Bronya on a snowy field: ice cards over the blurred army at the right, navy
/// type, and the gold of her coat.
pub const BRONYA_SNOW: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0xa2b9d3,
        panel: StyleTone(0xf3f6fb, 0.85),
        text: [0x1e2a4a, 0x4e5d82, 0x98a4c0],
        status: [0x2f8a5a, 0xa86a10, 0xc0392b],
        info: 0x2f5fb0,
        send: 0xb8862c,
    }
    .light()
    .with_clock(0xeef1f8)
    .with_date(0xe0e3ec),
    kind: StyleType::sans(6.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.27]),
};

/// Fu Xuan among constellations: violet glass over the starfield at both
/// edges, star lines in pale lilac.
pub const FU_XUAN_STARS: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x121732,
        panel: StyleTone(0x151a3a, 0.72),
        text: [0xefeaff, 0xbcb6dd, 0x6f6a9a],
        status: [0x8be0c0, 0xf5c26b, 0xff6b8b],
        info: 0xa68cff,
        send: 0xf2a9d8,
    }
    .dark()
    .with_clock(0xefeaff)
    .with_date(0xe4e2f1),
    kind: SANS_TYPE,
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, FAVORITE_CORNER_WIDTHS),
};

/// Nahida in the Sumeru forest: moss glass over the trees at the left, dendro
/// green and sun gold.
pub const NAHIDA_FOREST: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x2c3018,
        panel: StyleTone(0x1f2614, 0.72),
        text: [0xf3f2e2, 0xcfd4a8, 0x7f8a5a],
        status: [0xb6e36a, 0xf2c97a, 0xff7a6a],
        info: 0xb6e36a,
        send: 0xf2c97a,
    }
    .dark()
    .with_clock(0xf8f6e4)
    .with_date(0xeff0e2),
    kind: StyleType::sans(16.0),
    arrangement: corner_arrangement(StyleAnchor::Bottom, PanelGroup::Hosts, [0.25, 0.27]),
};

/// Focalors in blue blossoms: pale water cards and deep blue
/// type.
pub const FOCALORS_BLOSSOM: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0xb6d0f1,
        panel: StyleTone(0xf4f9ff, 0.84),
        text: [0x14284a, 0x4a628c, 0x98aac8],
        status: [0x2f8a5a, 0xa86a10, 0xc0392b],
        info: 0x2f6fd0,
        send: 0x3aa0b8,
    }
    .light()
    .with_clock(0x111e3a)
    .with_date(0x2b3952),
    kind: SANS_TYPE,
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, FAVORITE_CORNER_WIDTHS),
};

/// Kirara on a delivery ride: cream cards over the town at the left, dusk navy
/// type, and her cat green.
pub const KIRARA_DELIVERY: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0xd4cac9,
        panel: StyleTone(0xfbf7f2, 0.90),
        text: [0x2d3550, 0x5e678b, 0xa8aec4],
        status: [0x3f9a52, 0xa86a10, 0xc0392b],
        info: 0x3f9a52,
        send: 0xd86a8a,
    }
    .light()
    .with_clock(0x364067)
    .with_date(0x4e5673),
    kind: StyleType::sans(16.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.27]),
};

/// Furina in an open sky: navy glass over the sky at the left, white type, and
/// the blue of her roses.
pub const FURINA_SKY: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x314da1,
        panel: StyleTone(0x14245a, 0.72),
        text: [0xf5f9ff, 0xc8daf2, 0x8aa6d0],
        status: [0x8fe0c0, 0xffd98a, 0xff7a8a],
        info: 0x9fd2ff,
        send: 0xffd98a,
    }
    .dark()
    .with_clock(0x193459)
    .with_date(0x0f1f35),
    kind: StyleType::serif(112.0, 12.0),
    arrangement: corner_arrangement(StyleAnchor::Bottom, PanelGroup::Hosts, [0.25, 0.27]),
};

/// Ruan Mei by a plum window: blush cards in the light at the left, plum
/// type, and the teal of her dress.
pub const RUAN_MEI_BLOSSOM: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0xe6cfd8,
        panel: StyleTone(0xfff6f8, 0.84),
        text: [0x3a2a3c, 0x6e5a70, 0xb09aa8],
        status: [0x2f8a5a, 0xa86a10, 0xc0394b],
        info: 0x2f8a9a,
        send: 0xd0708e,
    }
    .light()
    .with_clock(0x423548)
    .with_date(0x4e4050),
    kind: StyleType::serif(112.0, 10.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.24, 0.24]),
};

/// Mavuika on a desert ride: sand cards under the sky at the right, ember
/// orange, and sky teal.
pub const MAVUIKA_RIDE: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0xcfc4ae,
        panel: StyleTone(0xfbf6ee, 0.90),
        text: [0x3a2a22, 0x7a6250, 0xb4a28e],
        status: [0x2f8a5a, 0xb06d00, 0xc62828],
        info: 0x2f8f94,
        send: 0xd2502a,
    }
    .light()
    .with_clock(0x412f28)
    .with_date(0x43362c),
    kind: StyleType::sans(8.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.27]),
};

/// Castorice in a violet garden: dusk glass over the trunks at the left, lilac
/// serif type.
pub const CASTORICE_GARDEN: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x42428b,
        panel: StyleTone(0x23224f, 0.76),
        text: [0xf3eff7, 0xc9c2ea, 0x8a84bc],
        status: [0x8fe0c0, 0xf5c26b, 0xff6b8b],
        info: 0xb9a6ff,
        send: 0xf2a8c8,
    }
    .dark()
    .with_clock(0xf3eff7)
    .with_date(0xd8d3f0),
    kind: StyleType::serif(112.0, 14.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.27]),
};

/// Yae Miko in a misty forest: paper cards in the mist at the left, ink type, and
/// one shrine red.
pub const YAE_MIST: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0xbdbdba,
        panel: StyleTone(0xf6f5f3, 0.84),
        text: [0x2f2626, 0x6b5a58, 0xa9a09e],
        status: [0x3a8a5a, 0xa86a10, 0xb23a48],
        info: 0xb23a48,
        send: 0xd97a8a,
    }
    .light()
    .with_clock(0x432327)
    .with_date(0x5f1f26),
    kind: StyleType::serif(112.0, 2.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.27]),
};

/// Shenhe and Ganyu under lanterns: amber glass at both warm edges, lantern
/// gold, and the ice blue of Shenhe.
pub const SHENHE_LANTERNS: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x3a2a22,
        panel: StyleTone(0x2a1d16, 0.72),
        text: [0xfff3e4, 0xe0c2a2, 0x9a7c62],
        status: [0xa6d6a0, 0xffcf7a, 0xff7a6a],
        info: 0xffcf7a,
        send: 0x8fc8e8,
    }
    .dark()
    .with_clock(0xfff3e4)
    .with_date(0xf8f2eb),
    kind: StyleType::serif(112.0, 8.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.23, 0.23]),
};

/// Furina sinking in deep water: teal glass at both edges, caustic aqua.
pub const FURINA_DEEP: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x1a2c4f,
        panel: StyleTone(0x0f1f3a, 0.72),
        text: [0xe8f8fa, 0xa8d4da, 0x5f8a9a],
        status: [0x7fe0c0, 0xf2c46d, 0xff7a8a],
        info: 0x3ac8d0,
        send: 0x9ad0ff,
    }
    .dark()
    .with_clock(0xe8f8fa)
    .with_date(0xe1f0f2),
    kind: SANS_TYPE,
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, FAVORITE_CORNER_WIDTHS),
};

/// Kafka in a ruined city: graphite glass over the debris at both edges, steel
/// type, and her magenta.
pub const KAFKA_RUINS: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x1b1a1f,
        panel: StyleTone(0x18171c, 0.72),
        text: [0xeef0f6, 0xb4b8c8, 0x6c6f80],
        status: [0x9fd0b0, 0xe8c06a, 0xff5a6a],
        info: 0xe06a9a,
        send: 0x9da6be,
    }
    .dark()
    .with_clock(0xeef0f6)
    .with_date(0xfbecf2),
    kind: MONO_TYPE,
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.24, 0.25]),
};

/// March 7th and Stelle at a snowy shrine: cocoa glass at both edges, lantern
/// amber, and March pink.
pub const MARCH_SHRINE: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x2c282f,
        panel: StyleTone(0x221d22, 0.72),
        text: [0xf8efe8, 0xd4b8aa, 0x8a7068],
        status: [0xa6d6a0, 0xf0b27a, 0xff6b6b],
        info: 0xf0b27a,
        send: 0xe88aa0,
    }
    .dark()
    .with_clock(0xfff4ea)
    .with_date(0xf2eae6),
    kind: StyleType::serif(112.0, 10.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.24, 0.24]),
};

/// Acheron in red rain: ash glass at the left, gray type, and one blood red.
pub const ACHERON_RAIN: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x332c2e,
        panel: StyleTone(0x1e1a1b, 0.72),
        text: [0xf4f0f0, 0xc8bcbc, 0x7a6e70],
        status: [0x9fd0b0, 0xe8c06a, 0xe04a5a],
        info: 0xe04a5a,
        send: 0xc8bcbc,
    }
    .dark()
    .with_clock(0xf4f0f0)
    .with_date(0xf8d9dc),
    kind: MONO_TYPE,
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.27]),
};

/// Odette on a starry floor (2026): navy glass over the dark sky at the left,
/// pale blue type, and the glow of her dress.
pub const ODETTE_STARS: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x0a0c22,
        panel: StyleTone(0x0c1030, 0.74),
        text: [0xe8f1fc, 0xa9c2e6, 0x5a6dab],
        status: [0x8fe0c0, 0xf2c46d, 0xff7a8a],
        info: 0x8bb3eb,
        send: 0xd0a6f0,
    }
    .dark()
    .with_clock(0xeef5ff),
    kind: StyleType::serif(112.0, 12.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.27]),
};

/// Yaoguang among theater masks (2026): indigo glass over the masks at the right,
/// mask orange, and one gold line.
pub const YAOGUANG_MASKS: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x1c1e43,
        panel: StyleTone(0x1a1838, 0.74),
        text: [0xf4eef2, 0xc2b6c8, 0x7a6a86],
        status: [0x8fe0c0, 0xe8c84a, 0xff6a5a],
        info: 0xf0a060,
        send: 0xe8c84a,
    }
    .dark()
    .with_clock(0xfff4ec)
    .with_date(0xfaddc6),
    kind: StyleType::sans(0.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.27]),
};

/// Jingliu before the full moon: navy glass over the clouds at both edges, moon
/// white, and sword blue.
pub const JINGLIU_MOON: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x0d1642,
        panel: StyleTone(0x0e1640, 0.74),
        text: [0xeef1f6, 0xa0b3d6, 0x5f70b0],
        status: [0x8fe0c0, 0xf2c46d, 0xff6b78],
        info: 0x7fd0ff,
        send: 0xc8d4ff,
    }
    .dark()
    .with_clock(0xffffff)
    .with_date(0xecf0f7),
    kind: StyleType::serif(112.0, 8.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.24, 0.24]),
};

/// Lumine and Aether among constellations: night blue glass at both edges, star
/// gold, and petal white.
pub const LUMINE_STARS: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x222346,
        panel: StyleTone(0x1c2246, 0.74),
        text: [0xf8f4f0, 0xc9d5eb, 0x6a7fae],
        status: [0x9fe0b0, 0xf2d28a, 0xff7a7a],
        info: 0xf2d28a,
        send: 0x9fc0ff,
    }
    .dark()
    .with_clock(0xfff8ee)
    .with_date(0xe5ebf5),
    kind: StyleType::serif(112.0, 10.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.24, 0.24]),
};

/// March 7th under meteors: plum glass over the pink sky at the right, rose and
/// periwinkle.
pub const MARCH_METEOR: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x4b3c65,
        panel: StyleTone(0x352a4c, 0.74),
        text: [0xfbf1f8, 0xd8c2dc, 0x8f7aa4],
        status: [0x8fe0c0, 0xf5c26b, 0xff6b8b],
        info: 0x8fd0ff,
        send: 0xf2a0c8,
    }
    .dark()
    .with_clock(0xfff6fb)
    .with_date(0xfbe1ee),
    kind: StyleType::sans(14.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.27]),
};

/// Fu Xuan among dark orbits: dusk glass over space at both edges, orchid type,
/// and ring gold.
pub const FU_XUAN_ORBIT: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x231d32,
        panel: StyleTone(0x211a30, 0.74),
        text: [0xf6eef6, 0xdcc0d1, 0x8e7a9c],
        status: [0x8fe0c0, 0xe8c86a, 0xff6b8b],
        info: 0xe8c86a,
        send: 0xe08ad8,
    }
    .dark()
    .with_clock(0xfff6fb)
    .with_date(0xf8f3f6),
    kind: StyleType::serif(112.0, 8.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.24, 0.22]),
};

/// Firefly in a night meadow: moss glass over the dark grass at both edges, and
/// firefly light.
pub const FIREFLY_MEADOW: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x181822,
        panel: StyleTone(0x141a18, 0.74),
        text: [0xeef2e6, 0xb8c8a8, 0x6a7a62],
        status: [0xb6e36a, 0xe8d07a, 0xff7a6a],
        info: 0xe8f0a0,
        send: 0x9fd0c0,
    }
    .dark()
    .with_clock(0xf6f8ea)
    .with_date(0xcbd7bf),
    kind: StyleType::sans(12.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.24, 0.25]),
};

/// Mualani under a Natlan sky: sky cards at the left, deep sea type, and surf
/// teal.
pub const MUALANI_SKY: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x7fabdf,
        panel: StyleTone(0xf4f9ff, 0.85),
        text: [0x182a4a, 0x4a628c, 0x98aac8],
        status: [0x2f8a5a, 0xa86a10, 0xc0392b],
        info: 0x1f8fb0,
        send: 0xe0704a,
    }
    .light()
    .with_clock(0x12233d)
    .with_date(0x0c1017),
    kind: StyleType::sans(16.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.27]),
};

/// Ayaka in frost and butterflies: ice cards over the pale right, indigo type,
/// and her ribbon red.
pub const AYAKA_FROST: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x9fb7e9,
        panel: StyleTone(0xf5f9ff, 0.84),
        text: [0x1e2a5a, 0x4f5f96, 0x9aa8cc],
        status: [0x2f8a5a, 0xa86a10, 0xc8405a],
        info: 0x3a5ac0,
        send: 0xc8405a,
    }
    .light()
    .with_clock(0x26306a)
    .with_date(0x2e3757),
    kind: StyleType::serif(112.0, 12.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.27]),
};

/// Robin with a gift in the snow: navy glass over the pines at the left, snow
/// white, and scarf violet.
pub const ROBIN_SNOW: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x283660,
        panel: StyleTone(0x1e2850, 0.81),
        text: [0xf0f2f5, 0xbec2d7, 0x7d88b0],
        status: [0x8fe0c0, 0xf2c46d, 0xff6a6a],
        info: 0x9fb8ff,
        send: 0xe06a6a,
    }
    .dark()
    .with_clock(0xffffff)
    .with_date(0xf0f1f6),
    kind: StyleType::sans(10.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.27]),
};

/// March 7th and Stelle at the fireworks: warm night glass at both edges,
/// spark gold, and lilac.
pub const MARCH_FIREWORKS: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x292d39,
        panel: StyleTone(0x24242e, 0.76),
        text: [0xfbf1ea, 0xe0beac, 0x978786],
        status: [0xa6d6a0, 0xf2d27a, 0xff7a6a],
        info: 0xf2d27a,
        send: 0xc8a8f0,
    }
    .dark()
    .with_clock(0xfff6ee)
    .with_date(0xefddd4),
    kind: StyleType::sans(10.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.24, 0.22]),
};

/// Firefly at a city sunrise: amber cards over the towers at the right, leaf
/// green, and sun gold.
pub const FIREFLY_SUNRISE: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x4e3a30,
        panel: StyleTone(0x3a2a24, 0.74),
        text: [0xfff4e6, 0xf3d4b0, 0xa8846a],
        status: [0x8fd0a0, 0xf3d495, 0xff7a6a],
        info: 0xf3d495,
        send: 0x8fd0a0,
    }
    .dark()
    .with_clock(0xfff8ec)
    .with_date(0xfcf4e3),
    kind: StyleType::serif(112.0, 8.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.27]),
};

/// Firefly at violet dusk: lilac glass at both edges, window gold, and sea
/// green.
pub const FIREFLY_DUSK: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x3e355f,
        panel: StyleTone(0x2e2850, 0.74),
        text: [0xf8f2ff, 0xcdb6eb, 0x8a7aa8],
        status: [0x7fd0c0, 0xf2d28a, 0xff7a8a],
        info: 0xf2d28a,
        send: 0x7fd0c0,
    }
    .dark()
    .with_clock(0x5a1a5a)
    .with_date(0x401f6b),
    kind: StyleType::sans(14.0),
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.23, 0.24]),
};

/// Castorice among white butterflies: slate glass at both edges, wing white,
/// and a violet accent.
pub const CASTORICE_BUTTERFLIES: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x363d51,
        panel: StyleTone(0x2a3044, 0.85),
        text: [0xeef2f8, 0xaabcd6, 0x6e7c98],
        status: [0x8fe0c0, 0xf2c46d, 0xff6b8b],
        info: 0xc6a6ff,
        send: 0xe8a8d0,
    }
    .dark()
    .with_clock(0x121a25)
    .with_date(0x212f43),
    kind: StyleType::serif(112.0, 12.0),
    arrangement: corner_arrangement(StyleAnchor::Bottom, PanelGroup::Hosts, [0.24, 0.24]),
};

/// Castorice in moonlit ruins: flat violet glass over the sky at the left, moon
/// white, and square corners as the pixel style.
pub const CASTORICE_RUINS: StatusStyle = StatusStyle {
    palette: PaletteColors {
        background: 0x383965,
        panel: StyleTone(0x30315a, 0.74),
        text: [0xf2f0ff, 0xc4c0e6, 0x8a85ba],
        status: [0x9fe0c0, 0xf2d08a, 0xff7a8a],
        info: 0xe8e6ff,
        send: 0xf0a8c8,
    }
    .dark()
    .with_clock(0xffffff)
    .with_date(0xe1dff2),
    kind: MONO_TYPE,
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.27]),
};
