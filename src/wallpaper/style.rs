//! Built-in display layouts and palettes. The values of each preset are in `presets.toml`.

use std::sync::LazyLock;

use gpui::{Hsla, rgb};
use serde::Deserialize;

use crate::fonts::{STATUS_MONO_FONT_FAMILY, STATUS_SANS_FONT_FAMILY, STATUS_SERIF_FONT_FAMILY};

/// All presets in gallery order, with the solid background first.
static PRESETS: LazyLock<Vec<(String, StatusStyle)>> = LazyLock::new(|| {
    let file: PresetFile =
        toml::from_str(include_str!("presets.toml")).expect("a test reads the embedded presets");
    let presets = file.preset.into_iter();
    presets.map(|row| (row.id.clone(), row.into())).collect()
});

/// Neutral style for a fresh profile and imported images.
pub static PLAIN_STATUS_STYLE: LazyLock<StatusStyle> =
    LazyLock::new(|| *StatusStyleName::PLAIN.style());

/// A built-in status style, as its position in `presets.toml`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StatusStyleName(usize);

impl StatusStyleName {
    /// Neutral display without an image.
    pub const PLAIN: Self = Self(0);

    /// Every preset with artwork, in gallery order.
    pub fn artworks() -> impl Iterator<Item = Self> {
        (1..PRESETS.len()).map(Self)
    }

    /// Kebab-case style name, such as `cyrene-bow`.
    pub fn style_name_text(self) -> &'static str {
        &PRESETS[self.0].0
    }

    /// Style with this kebab-case name, such as `cyrene-bow`.
    pub fn status_style_from_text(text: &str) -> Option<Self> {
        PRESETS.iter().position(|(id, _)| id == text).map(Self)
    }

    pub fn style(self) -> &'static StatusStyle {
        &PRESETS[self.0].1
    }
}

/// One color with its opacity.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
pub struct StyleTone(pub u32, pub f32);

impl StyleTone {
    /// GPUI color of this tone.
    pub fn status_color(self) -> Hsla {
        Hsla::from(rgb(self.0)).opacity(self.1)
    }

    /// Mix each red, green, blue and opacity value, from `self` at 0 to `to` at 1.
    fn blend(self, to: Self, progress: f32) -> Self {
        let mix = |from: f32, to: f32| from + (to - from) * progress;
        let (from_bytes, to_bytes) = (self.0.to_be_bytes(), to.0.to_be_bytes());
        let channels =
            std::array::from_fn(|i| mix(from_bytes[i].into(), to_bytes[i].into()).round() as u8);
        Self(u32::from_be_bytes(channels), mix(self.1, to.1))
    }
}

/// Colors of one status style.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StylePalette {
    /// Window color without a wallpaper, and while the wallpaper loads.
    pub background: StyleTone,
    /// Layer over the whole wallpaper.
    pub scrim: StyleTone,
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

impl StylePalette {
    /// Colors between two palettes, for controls that stay in place while the wallpaper slides.
    pub fn blend(self, to: Self, progress: f32) -> Self {
        let mix = |from: StyleTone, to| from.blend(to, progress.clamp(0., 1.));
        Self {
            background: mix(self.background, to.background),
            scrim: mix(self.scrim, to.scrim),
            panel: mix(self.panel, to.panel),
            panel_border: mix(self.panel_border, to.panel_border),
            track: mix(self.track, to.track),
            text: mix(self.text, to.text),
            muted: mix(self.muted, to.muted),
            faint: mix(self.faint, to.faint),
            ok: mix(self.ok, to.ok),
            warn: mix(self.warn, to.warn),
            bad: mix(self.bad, to.bad),
            info: mix(self.info, to.info),
            receive: mix(self.receive, to.receive),
            send: mix(self.send, to.send),
            clock: mix(self.clock, to.clock),
            date: mix(self.date, to.date),
        }
    }
}

/// Fonts and size of the clock, and the font of the panel titles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StyleType {
    pub clock_family: &'static str,
    /// Clock text size, in design pixels.
    pub clock_size: f32,
    pub title_family: &'static str,
    /// `true` gives the semibold weight to the panel titles.
    pub title_semibold: bool,
    /// Panel corner radius, in design pixels.
    pub radius: f32,
}

/// Vertical place of a block in a panel area.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum StyleAnchor {
    #[default]
    Top,
    Bottom,
}

/// Panel group: the host cards, or the services, disks, and tailnet panels.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum PanelGroup {
    #[default]
    Hosts,
    Others,
}

/// One side area of the screen: a column at the left or the right edge.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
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

/// Where the clock and the panels go.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StyleArrangement {
    /// Clock at the top, all panels in a band at the bottom.
    Band,
    /// A column at the left edge and one at the right edge. The middle
    /// stays free for the art.
    Sides { left: StyleArea, right: StyleArea },
}

/// One status style: palette, type, and arrangement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StatusStyle {
    pub palette: StylePalette,
    pub kind: StyleType,
    pub arrangement: StyleArrangement,
}

#[derive(Deserialize)]
struct PresetFile {
    preset: Vec<PresetRow>,
}

/// One preset as `presets.toml` writes it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PresetRow {
    id: String,
    #[serde(default)]
    shade: Shade,
    background: u32,
    panel: StyleTone,
    /// Main, muted and faint text.
    text: [u32; 3],
    /// OK, warning and error.
    status: [u32; 3],
    traffic: TrafficRow,
    #[serde(default)]
    overlays: OverlayRow,
    #[serde(default)]
    heading: HeadingRow,
    font: FontRow,
    layout: LayoutRow,
}

/// Selects the overlays of a preset that sets none.
#[derive(Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Shade {
    #[default]
    Dark,
    Light,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TrafficRow {
    info: u32,
    send: u32,
    /// Default: `info`.
    receive: Option<u32>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct OverlayRow {
    scrim: Option<StyleTone>,
    panel_border: Option<StyleTone>,
    track: Option<StyleTone>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct HeadingRow {
    /// Default: the main text color.
    clock: Option<u32>,
    /// Default: the muted text color.
    date: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FontRow {
    face: Face,
    #[serde(default)]
    radius: f32,
    clock_size: Option<f32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Face {
    Serif,
    Sans,
    /// Large sans clock and mono panel titles.
    SansMono,
    Mono,
}

/// The clock and one group are at the left edge, the other group is at the right.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LayoutRow {
    /// Width of the left and the right area.
    widths: [f32; 2],
    #[serde(default)]
    clock: StyleAnchor,
    #[serde(default)]
    left: PanelGroup,
}

impl From<PresetRow> for StatusStyle {
    fn from(row: PresetRow) -> Self {
        let solid = |hex| StyleTone(hex, 1.0);
        let [text, muted, faint] = row.text;
        let [ok, warn, bad] = row.status.map(solid);
        let [scrim, panel_border, track] = match row.shade {
            Shade::Dark => [(row.background, 0.08), (muted, 0.24), (text, 0.14)],
            Shade::Light => [(0xffffff, 0.0), (text, 0.16), (text, 0.12)],
        }
        .map(|(color, opacity)| StyleTone(color, opacity));
        Self {
            palette: StylePalette {
                background: solid(row.background),
                scrim: row.overlays.scrim.unwrap_or(scrim),
                panel: row.panel,
                panel_border: row.overlays.panel_border.unwrap_or(panel_border),
                track: row.overlays.track.unwrap_or(track),
                text: solid(text),
                muted: solid(muted),
                faint: solid(faint),
                ok,
                warn,
                bad,
                info: solid(row.traffic.info),
                receive: solid(row.traffic.receive.unwrap_or(row.traffic.info)),
                send: solid(row.traffic.send),
                clock: solid(row.heading.clock.unwrap_or(text)),
                date: solid(row.heading.date.unwrap_or(muted)),
            },
            kind: row.font.into(),
            arrangement: row.layout.into(),
        }
    }
}

impl From<FontRow> for StyleType {
    fn from(row: FontRow) -> Self {
        let (clock_family, title_family, clock_size) = match row.face {
            Face::Serif => (STATUS_SERIF_FONT_FAMILY, STATUS_SERIF_FONT_FAMILY, 112.),
            Face::Sans => (STATUS_SANS_FONT_FAMILY, STATUS_SANS_FONT_FAMILY, 112.),
            Face::SansMono => (STATUS_SANS_FONT_FAMILY, STATUS_MONO_FONT_FAMILY, 128.),
            Face::Mono => (STATUS_MONO_FONT_FAMILY, STATUS_MONO_FONT_FAMILY, 112.),
        };
        Self {
            clock_family,
            clock_size: row.clock_size.unwrap_or(clock_size),
            title_family,
            title_semibold: !matches!(row.face, Face::Serif),
            radius: row.radius,
        }
    }
}

impl From<LayoutRow> for StyleArrangement {
    fn from(row: LayoutRow) -> Self {
        const HOSTS: &[PanelGroup] = &[PanelGroup::Hosts];
        const OTHERS: &[PanelGroup] = &[PanelGroup::Others];
        let (left_groups, right_groups) = match row.left {
            PanelGroup::Hosts => (HOSTS, OTHERS),
            PanelGroup::Others => (OTHERS, HOSTS),
        };
        Self::Sides {
            left: StyleArea {
                width: row.widths[0],
                clock: Some(row.clock),
                groups: left_groups,
                panels: match row.clock {
                    StyleAnchor::Top => StyleAnchor::Bottom,
                    StyleAnchor::Bottom => StyleAnchor::Top,
                },
            },
            right: StyleArea {
                width: row.widths[1],
                clock: None,
                groups: right_groups,
                panels: StyleAnchor::Bottom,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_the_ones_in_the_public_list_and_keep_the_middle_free() {
        let list = include_str!("../../WALLPAPERS.md").lines();
        let ids = list.filter_map(|line| line.strip_prefix("| `")?.split('`').next());
        let presets: Vec<_> = StatusStyleName::artworks().collect();
        let names: Vec<_> = presets.iter().map(|name| name.style_name_text()).collect();
        assert_eq!(names, ids.collect::<Vec<_>>());
        assert_eq!(StatusStyleName::PLAIN.style_name_text(), "plain");
        assert_eq!(StatusStyleName::status_style_from_text("unknown"), None);
        for name in presets {
            let id = name.style_name_text();
            assert_eq!(StatusStyleName::status_style_from_text(id), Some(name));
            let StyleArrangement::Sides { left, right } = name.style().arrangement else {
                panic!("{id} needs a corner layout");
            };
            assert!(left.width > 0. && right.width > 0., "{id}");
            assert!(left.width + right.width <= 0.6, "{id} covers the middle");
        }
    }

    #[test]
    fn blended_palettes_start_and_end_at_their_wallpapers() {
        let middle = StyleTone(0x000000, 0.0).blend(StyleTone(0xff8040, 1.0), 0.5);
        assert_eq!(middle, StyleTone(0x804020, 0.5));
        let [from, to] = [PRESETS[0].1.palette, PRESETS[1].1.palette];
        assert_eq!(from.blend(to, 0.).text, from.text);
        assert_eq!(from.blend(to, 7.).panel, to.panel);
    }
}
