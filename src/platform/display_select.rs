//! Status display selection: which GPUI display shows the status window.

use std::rc::Rc;

use crate::platform::status_display::DisplaySelector;
use gpui::{App, Bounds, DisplayId, Pixels, PlatformDisplay};

/// The display chosen for the status window, with a label for the controls.
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayChoice {
    pub id: DisplayId,
    pub bounds: Bounds<Pixels>,
    pub label: String,
    /// Whether the selected display can host a Wayland fullscreen layer surface.
    pub layer_shell: bool,
}

/// Platform displays and their bounds in compositor coordinates.
pub(crate) struct StatusDisplays {
    displays: Vec<(Rc<dyn PlatformDisplay>, Bounds<Pixels>)>,
    layer_shell: bool,
}

impl StatusDisplays {
    /// Read outputs in left-to-right, top-to-bottom order.
    pub(crate) fn read(
        cx: &App,
        #[cfg(target_os = "linux")] layout: Option<&super::status_wayland::WaylandOutputLayout>,
    ) -> Self {
        #[cfg(target_os = "linux")]
        let layer_shell = layout.is_some_and(|layout| layout.layer_shell);
        #[cfg(not(target_os = "linux"))]
        let layer_shell = false;
        let mut displays: Vec<_> = cx
            .displays()
            .into_iter()
            .map(|display| {
                let bounds = display.bounds();
                #[cfg(target_os = "linux")]
                let bounds = layout
                    .and_then(|layout| {
                        display
                            .uuid()
                            .ok()
                            .and_then(|id| layout.bounds.get(&id).copied())
                    })
                    .unwrap_or(bounds);
                (display, bounds)
            })
            .collect();
        displays.sort_by(|(_, a), (_, b)| {
            f32::from(a.origin.x)
                .total_cmp(&f32::from(b.origin.x))
                .then_with(|| f32::from(a.origin.y).total_cmp(&f32::from(b.origin.y)))
        });
        Self {
            layer_shell: layer_shell && displays.len() > 1,
            displays,
        }
    }

    /// Select the next numbered display after the current display.
    pub(crate) fn next_display(&self, current: Option<DisplayId>) -> Option<DisplaySelector> {
        let index = current
            .and_then(|id| {
                self.displays
                    .iter()
                    .position(|(display, _)| display.id() == id)
            })
            .unwrap_or(0);
        (!self.displays.is_empty())
            .then(|| DisplaySelector::Number((index + 1) % self.displays.len() + 1))
    }

    /// Choose the display for the requested selector.
    pub(crate) fn choose(&self, selector: DisplaySelector, cx: &App) -> Option<DisplayChoice> {
        let displays: Vec<_> = self
            .displays
            .iter()
            .map(|(display, _)| display.clone())
            .collect();
        let choice = |display: &Rc<dyn PlatformDisplay>, detail: &str| {
            let index = self
                .displays
                .iter()
                .position(|(entry, _)| entry.id() == display.id())?;
            Some(DisplayChoice {
                id: display.id(),
                bounds: self.displays.get(index)?.1,
                label: format!("Display {} of {} ({detail})", index + 1, displays.len()),
                layer_shell: self.layer_shell,
            })
        };
        match selector {
            DisplaySelector::Last => choice(displays.last()?, "last"),
            DisplaySelector::Number(number) => choice(
                displays.get(number - 1).or_else(|| displays.first())?,
                "selected",
            ),
            DisplaySelector::Primary => {
                let (display, detail) = primary_or_first(cx, &displays)?;
                choice(&display, detail)
            }
            DisplaySelector::Auto => {
                #[cfg(target_os = "windows")]
                {
                    use crate::platform::display_windows::find_physical_windows_display;
                    if let Some((display, detail)) = find_physical_windows_display(&displays) {
                        return choice(&display, &detail);
                    }
                }
                let (display, detail) = primary_or_first(cx, &displays)?;
                choice(&display, detail)
            }
        }
    }
}

/// Returns the primary display, or the first display when the platform
/// reports no primary display. Wayland in GPUI reports none.
fn primary_or_first(
    cx: &App,
    displays: &[Rc<dyn PlatformDisplay>],
) -> Option<(Rc<dyn PlatformDisplay>, &'static str)> {
    cx.primary_display()
        .and_then(|primary| displays.iter().find(|d| d.id() == primary.id()).cloned())
        .map(|display| (display, "primary"))
        .or_else(|| {
            displays
                .first()
                .cloned()
                .map(|display| (display, "first display"))
        })
}
