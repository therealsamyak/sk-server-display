//! Btop window colors derived from the active wallpaper palette.

use gpui::{Hsla, Rgba, rgb};

use crate::{dashboard::theme::StatusTheme, wallpaper::StatusStyle};

const TEXT_CONTRAST: f32 = 4.5;

#[derive(Clone, Copy)]
pub(super) struct BtopPalette {
    /// Text, accent, and meter colors inside the btop window.
    pub(super) theme: StatusTheme,
    /// Fill for the btop window.
    pub(super) surface: Hsla,
    pub(super) section_border_opacity: f32,
}

impl BtopPalette {
    /// Adapt the active wallpaper colors to a separate btop window.
    pub(super) fn from_wallpaper(style: StatusStyle) -> Self {
        let mut palette = style.palette;
        let panel = rgb(palette.panel.0);
        let panel_luminance = relative_luminance(panel);
        if panel_luminance <= relative_luminance(rgb(palette.text.0)) {
            return Self {
                theme: StatusTheme(palette),
                surface: palette.background.status_color().alpha(0.96),
                section_border_opacity: 0.7,
            };
        }

        // Light presets choose their text for the pale panel. The window color
        // belongs behind the wallpaper and can be a much more saturated hue.
        for tone in [
            &mut palette.text,
            &mut palette.muted,
            &mut palette.faint,
            &mut palette.ok,
            &mut palette.warn,
            &mut palette.bad,
            &mut palette.info,
            &mut palette.receive,
            &mut palette.send,
        ] {
            tone.0 = readable_ink(tone.0, panel_luminance);
            tone.1 = 1.0;
        }
        palette.panel_border.1 = palette.panel_border.1.max(0.36);

        Self {
            theme: StatusTheme(palette),
            surface: panel.into(),
            section_border_opacity: 0.85,
        }
    }
}

/// Darken the ink toward black, as little as the contrast needs.
fn readable_ink(color: u32, panel_luminance: f32) -> u32 {
    let maximum_luminance = (panel_luminance + 0.05) / TEXT_CONTRAST - 0.05;
    let [_, red, green, blue] = color.to_be_bytes();
    (0..=255_u32)
        .rev()
        .map(|light| {
            let [red, green, blue] = [red, green, blue].map(|c| u32::from(c) * light / 255);
            red << 16 | green << 8 | blue
        })
        .find(|ink| relative_luminance(rgb(*ink)) <= maximum_luminance)
        .unwrap_or(0)
}

/// WCAG relative luminance for a color in sRGB.
fn relative_luminance(color: Rgba) -> f32 {
    let linear = |channel: f32| {
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dashboard::graph::GRAPH_BAR_OPACITY;
    use crate::wallpaper::WallpaperId;

    #[test]
    fn btop_light_presets_keep_text_and_plot_marks_readable() {
        for name in ["focalors-blossom", "yolanda-nahida"] {
            let id = WallpaperId::from_text(name);
            let style = id.resolve_wallpaper_style(&[]);
            let palette = BtopPalette::from_wallpaper(style);
            let surface = Rgba::from(palette.surface);
            assert_eq!(
                palette.surface,
                style.palette.panel.status_color().alpha(1.0)
            );

            let theme = palette.theme;
            let accents = [
                theme.ok(),
                theme.warn(),
                theme.bad(),
                theme.info(),
                theme.receive(),
                theme.send(),
            ];
            let contrast = |ink: Hsla| {
                (relative_luminance(surface) + 0.05)
                    / (relative_luminance(surface.blend(ink.into())) + 0.05)
            };
            let text = [theme.text(), theme.muted(), theme.faint()];
            for color in text.into_iter().chain(accents) {
                let ratio = contrast(color);
                assert!(ratio >= 4.5, "{name}: text contrast {ratio:.2}");
            }
            for color in accents {
                let ratio = contrast(color.opacity(palette.section_border_opacity));
                assert!(ratio >= 3.0, "{name}: section border contrast {ratio:.2}");
                let ratio = contrast(color.opacity(GRAPH_BAR_OPACITY));
                assert!(ratio >= 3.0, "{name}: plot mark contrast {ratio:.2}");
            }
        }
    }
}
