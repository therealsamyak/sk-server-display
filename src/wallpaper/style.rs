//! Built-in display layouts and palettes.

use std::sync::OnceLock;

use gpui::{Hsla, rgb};
use serde::{Deserialize, Serialize};

use crate::fonts::{STATUS_MONO_FONT_FAMILY, STATUS_SANS_FONT_FAMILY, STATUS_SERIF_FONT_FAMILY};
mod contest;
mod winners;
mod yolanda;

macro_rules! register_status_styles {
    ($($(#[$attribute:meta])* $name:ident => $style:path),+ $(,)?) => {
        /// Name of a built-in status style, such as `cyrene-bow`.
        #[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
        #[serde(rename_all = "kebab-case")]
        pub enum StatusStyleName {
            $($(#[$attribute])* $name),+
        }

        /// Every built-in status style in the order used by the picker.
        pub const ALL_STATUS_STYLES: [StatusStyleName; 60] = [
            $(StatusStyleName::$name),+
        ];

        /// Built-in status style with this name.
        pub fn status_style_by_name(name: StatusStyleName) -> &'static StatusStyle {
            match name {
                $(StatusStyleName::$name => &$style),+
            }
        }
    };
}

register_status_styles! {
    /// Neutral display without an image.
    Plain => PLAIN_STATUS_STYLE,
    Hills => HILLS,
    YolandaKokomi => yolanda::YOLANDA_KOKOMI,
    YolandaNilou => yolanda::YOLANDA_NILOU,
    YolandaRaiden => yolanda::YOLANDA_RAIDEN,
    YolandaAcheron => yolanda::YOLANDA_ACHERON,
    YolandaNahida => yolanda::YOLANDA_NAHIDA,
    YolandaFugue => yolanda::YOLANDA_FUGUE,
    YolandaAglaea => yolanda::YOLANDA_AGLAEA,
    YolandaEvernight => yolanda::YOLANDA_EVERNIGHT,
    YolandaYaoguang => yolanda::YOLANDA_YAOGUANG,
    FurinaBalloon => contest::FURINA_BALLOON,
    RosariaRuins => contest::ROSARIA_RUINS,
    LumineCathedral => contest::LUMINE_CATHEDRAL,
    AyakaMoonlit => contest::AYAKA_MOONLIT,
    KeqingWedding => contest::KEQING_WEDDING,
    BronyaSnow => contest::BRONYA_SNOW,
    FuXuanStars => contest::FU_XUAN_STARS,
    NahidaForest => contest::NAHIDA_FOREST,
    FocalorsBlossom => contest::FOCALORS_BLOSSOM,
    KiraraDelivery => contest::KIRARA_DELIVERY,
    FurinaSky => contest::FURINA_SKY,
    RuanMeiBlossom => contest::RUAN_MEI_BLOSSOM,
    MavuikaRide => contest::MAVUIKA_RIDE,
    CastoriceGarden => contest::CASTORICE_GARDEN,
    YaeMist => contest::YAE_MIST,
    ShenheLanterns => contest::SHENHE_LANTERNS,
    FurinaDeep => contest::FURINA_DEEP,
    KafkaRuins => contest::KAFKA_RUINS,
    MarchShrine => contest::MARCH_SHRINE,
    AcheronRain => contest::ACHERON_RAIN,
    OdetteStars => contest::ODETTE_STARS,
    YaoguangMasks => contest::YAOGUANG_MASKS,
    JingliuMoon => contest::JINGLIU_MOON,
    LumineStars => contest::LUMINE_STARS,
    MarchMeteor => contest::MARCH_METEOR,
    FuXuanOrbit => contest::FU_XUAN_ORBIT,
    FireflyMeadow => contest::FIREFLY_MEADOW,
    MualaniSky => contest::MUALANI_SKY,
    AyakaFrost => contest::AYAKA_FROST,
    RobinSnow => contest::ROBIN_SNOW,
    MarchFireworks => contest::MARCH_FIREWORKS,
    FireflySunrise => contest::FIREFLY_SUNRISE,
    FireflyDusk => contest::FIREFLY_DUSK,
    CastoriceButterflies => contest::CASTORICE_BUTTERFLIES,
    CastoriceRuins => contest::CASTORICE_RUINS,
    TrailblazersOrbit => winners::TRAILBLAZERS_ORBIT,
    CyreneBow => winners::CYRENE_BOW,
    PearlWater => winners::PEARL_WATER,
    StelleShards => winners::STELLE_SHARDS,
    SparxieStage => winners::SPARXIE_STAGE,
    KafkaCity => winners::KAFKA_CITY,
    AglaeaMeadow => winners::AGLAEA_MEADOW,
    CastoriceViolet => winners::CASTORICE_VIOLET,
    CyreneFlowers => winners::CYRENE_FLOWERS,
    RobinConcert => winners::ROBIN_CONCERT,
    SparkleMaple => winners::SPARKLE_MAPLE,
    AcheronEclipse => winners::ACHERON_ECLIPSE,
    HuntersDaylight => winners::HUNTERS_DAYLIGHT,
    LumineLinen => winners::LUMINE_LINEN,
}

/// One color with its opacity.
#[derive(Clone, Copy, Debug)]
pub struct StyleTone(pub u32, pub f32);

impl StyleTone {
    /// GPUI color of this tone.
    pub fn status_color(self) -> Hsla {
        Hsla::from(rgb(self.0)).opacity(self.1)
    }

    /// Mix each red, green, blue and opacity value, from `self` at 0 to `to` at 1.
    fn blend(self, to: Self, progress: f32) -> Self {
        let mix = |from: f32, to: f32| from + (to - from) * progress;
        let [_, red, green, blue] = self.0.to_be_bytes();
        let [_, to_red, to_green, to_blue] = to.0.to_be_bytes();
        let channel = |from: u8, to: u8| mix(from.into(), to.into()).round() as u8;
        Self(
            u32::from_be_bytes([
                0,
                channel(red, to_red),
                channel(green, to_green),
                channel(blue, to_blue),
            ]),
            mix(self.1, to.1),
        )
    }
}

/// Opaque tone from a hex color.
const fn solid(hex: u32) -> StyleTone {
    StyleTone(hex, 1.0)
}

/// Colors of one status style.
#[derive(Clone, Copy, Debug)]
pub struct StylePalette {
    /// Window color without a wallpaper, and while the wallpaper loads.
    pub background: StyleTone,
    /// Layer over the whole wallpaper.
    pub scrim: StyleTone,
    /// Layer behind each panel area. It fades out toward the art.
    pub shade: StyleTone,
    pub panel: StyleTone,
    pub panel_border: StyleTone,
    pub track: StyleTone,
    pub text: StyleTone,
    pub muted: StyleTone,
    pub faint: StyleTone,
    pub ok: StyleTone,
    pub warn: StyleTone,
    pub bad: StyleTone,
    pub info: StyleTone,
    pub receive: StyleTone,
    pub send: StyleTone,
    pub clock: StyleTone,
    pub date: StyleTone,
}

/// Colors shared by the light and dark preset palettes.
struct PaletteColors {
    background: u32,
    panel: StyleTone,
    // Main, muted, and faint text.
    text: [u32; 3],
    // OK, warning, and error indicators.
    status: [u32; 3],
    info: u32,
    send: u32,
}

impl PaletteColors {
    const fn dark(self) -> StylePalette {
        let [text, muted, _] = self.text;
        self.with_overlays([
            StyleTone(self.background, 0.08),
            StyleTone(self.background, 0.55),
            StyleTone(muted, 0.24),
            StyleTone(text, 0.14),
        ])
    }

    const fn light(self) -> StylePalette {
        let [text, _, _] = self.text;
        self.with_overlays([
            StyleTone(0xffffff, 0.0),
            StyleTone(self.panel.0, 0.32),
            StyleTone(text, 0.16),
            StyleTone(text, 0.12),
        ])
    }

    const fn with_overlays(
        &self,
        [scrim, shade, panel_border, track]: [StyleTone; 4],
    ) -> StylePalette {
        let [text, muted, faint] = self.text;
        let [ok, warn, bad] = self.status;
        StylePalette {
            background: solid(self.background),
            scrim,
            shade,
            panel: self.panel,
            panel_border,
            track,
            text: solid(text),
            muted: solid(muted),
            faint: solid(faint),
            ok: solid(ok),
            warn: solid(warn),
            bad: solid(bad),
            info: solid(self.info),
            receive: solid(self.info),
            send: solid(self.send),
            clock: solid(text),
            date: solid(muted),
        }
    }
}

impl StylePalette {
    /// Colors between two palettes, for controls that stay in place while the wallpaper slides.
    pub fn blend(self, to: Self, progress: f32) -> Self {
        let progress = progress.clamp(0., 1.);
        macro_rules! blend_tones {
            ($($tone:ident),+ $(,)?) => {
                Self { $($tone: self.$tone.blend(to.$tone, progress)),+ }
            };
        }
        blend_tones!(
            background,
            scrim,
            shade,
            panel,
            panel_border,
            track,
            text,
            muted,
            faint,
            ok,
            warn,
            bad,
            info,
            receive,
            send,
            clock,
            date,
        )
    }

    const fn with_clock(mut self, clock: u32) -> Self {
        self.clock = solid(clock);
        self
    }

    const fn with_date(mut self, date: u32) -> Self {
        self.date = solid(date);
        self
    }

    const fn with_receive(mut self, receive: u32) -> Self {
        self.receive = solid(receive);
        self
    }
}

/// Fonts and size of the clock, and the font of the panel titles.
#[derive(Clone, Copy, Debug)]
pub struct StyleType {
    pub clock_family: &'static str,
    /// `true` gives the light weight. Plex Mono has no light weight.
    pub clock_light: bool,
    /// Clock text size, in design pixels.
    pub clock_size: f32,
    pub title_family: &'static str,
    /// `true` gives the semibold weight to the panel titles.
    pub title_semibold: bool,
    /// Panel corner radius, in design pixels.
    pub radius: f32,
}

/// Vertical place of a block in a panel area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StyleAnchor {
    Top,
    Bottom,
}

/// Panel group: the host cards, or the services, disks, and tailnet panels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelGroup {
    Hosts,
    Others,
}

/// One side area of the screen: a column at the left or the right edge.
#[derive(Clone, Copy, Debug)]
pub struct StyleArea {
    /// Part of the window width, from 0 to 1. Zero: no area.
    pub width: f32,
    /// Place of the clock and the alerts. `None`: the clock is not here.
    pub clock: Option<StyleAnchor>,
    /// Panel groups, one column each, from the outer edge inward.
    pub groups: &'static [PanelGroup],
    /// Place of the panel columns.
    pub panels: StyleAnchor,
}

/// An empty side area.
pub(super) const NO_AREA: StyleArea = StyleArea {
    width: 0.0,
    clock: None,
    groups: &[],
    panels: StyleAnchor::Top,
};

/// Where the clock and the panels go.
#[derive(Clone, Copy, Debug)]
pub enum StyleArrangement {
    /// Clock at the top, all panels in a band at the bottom.
    Band,
    /// A column at the left edge and one at the right edge. The middle
    /// stays free for the art.
    Sides { left: StyleArea, right: StyleArea },
}

/// Assign the clock and two widget groups to the three corners below or beside the toolbar.
const fn corner_arrangement(
    clock: StyleAnchor,
    left_group: PanelGroup,
    [left_width, right_width]: [f32; 2],
) -> StyleArrangement {
    let (left_groups, right_groups): (&[_], &[_]) = match left_group {
        PanelGroup::Hosts => (&[PanelGroup::Hosts], &[PanelGroup::Others]),
        PanelGroup::Others => (&[PanelGroup::Others], &[PanelGroup::Hosts]),
    };
    let left_panels = match clock {
        StyleAnchor::Top => StyleAnchor::Bottom,
        StyleAnchor::Bottom => StyleAnchor::Top,
    };
    StyleArrangement::Sides {
        left: StyleArea {
            width: left_width,
            clock: Some(clock),
            groups: left_groups,
            panels: left_panels,
        },
        right: StyleArea {
            width: right_width,
            clock: None,
            groups: right_groups,
            panels: StyleAnchor::Bottom,
        },
    }
}

/// One status style: palette, type, and arrangement.
#[derive(Clone, Copy, Debug)]
pub struct StatusStyle {
    pub palette: StylePalette,
    pub kind: StyleType,
    pub arrangement: StyleArrangement,
}

impl StatusStyleName {
    /// Kebab-case style name, such as `cyrene-bow`.
    pub fn style_name_text(self) -> &'static str {
        static NAMES: OnceLock<Vec<String>> = OnceLock::new();
        let names = NAMES.get_or_init(|| {
            ALL_STATUS_STYLES
                .iter()
                .map(|name| match serde_json::to_value(name) {
                    Ok(serde_json::Value::String(text)) => text,
                    other => unreachable!("{name:?} must serialize as a string, not {other:?}"),
                })
                .collect()
        });
        &names[self as usize]
    }

    /// Style with this kebab-case name, such as `cyrene-bow`.
    pub fn status_style_from_text(text: &str) -> Option<Self> {
        ALL_STATUS_STYLES
            .into_iter()
            .find(|name| name.style_name_text() == text)
    }
}

impl StyleType {
    const fn serif(clock_size: f32, radius: f32) -> Self {
        Self {
            clock_family: STATUS_SERIF_FONT_FAMILY,
            clock_light: true,
            clock_size,
            title_family: STATUS_SERIF_FONT_FAMILY,
            title_semibold: false,
            radius,
        }
    }

    const fn sans(radius: f32) -> Self {
        Self {
            clock_size: 112.0,
            title_family: STATUS_SANS_FONT_FAMILY,
            radius,
            ..SANS_TYPE
        }
    }
}

const MONO_TYPE: StyleType = StyleType {
    clock_family: STATUS_MONO_FONT_FAMILY,
    clock_light: false,
    clock_size: 112.0,
    title_family: STATUS_MONO_FONT_FAMILY,
    title_semibold: true,
    radius: 0.0,
};

const SANS_TYPE: StyleType = StyleType {
    clock_family: STATUS_SANS_FONT_FAMILY,
    clock_light: true,
    clock_size: 128.0,
    title_family: STATUS_MONO_FONT_FAMILY,
    title_semibold: true,
    radius: 8.0,
};

/// Matching left and right column widths for the personal favorite presets.
const FAVORITE_CORNER_WIDTHS: [f32; 2] = [0.27; 2];

/// Neutral palette for a fresh profile and imported images.
pub const PLAIN_STATUS_STYLE: StatusStyle = StatusStyle {
    palette: StylePalette {
        background: solid(0x111b27),
        panel: solid(0x172535),
        scrim: StyleTone(0, 0.),
        ..HILLS.palette
    },
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.30, 0.30]),
    ..HILLS
};

/// Landscape palette with muted panels.
const HILLS: StatusStyle = StatusStyle {
    palette: StylePalette {
        background: solid(0x10151c),
        scrim: StyleTone(0x000000, 0.28),
        shade: StyleTone(0x000000, 0.0),
        panel: StyleTone(0x0c1016, 0.78),
        panel_border: StyleTone(0xffffff, 0.10),
        track: StyleTone(0xffffff, 0.10),
        text: solid(0xeef1f4),
        muted: solid(0x9aa4af),
        faint: solid(0x5f6873),
        ok: solid(0x3fb950),
        warn: solid(0xd29922),
        bad: solid(0xf85149),
        info: solid(0x58a6ff),
        receive: solid(0x58a6ff),
        send: solid(0xbc8cff),
        clock: solid(0xffffff),
        date: solid(0xffffff),
    },
    kind: SANS_TYPE,
    arrangement: corner_arrangement(StyleAnchor::Top, PanelGroup::Hosts, [0.25, 0.27]),
};

#[cfg(test)]
mod tests;
