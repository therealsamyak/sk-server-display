//! Status display selection: which GPUI display shows the status window.

use std::rc::Rc;

use crate::platform::display::DisplaySelector;
use gpui::{App, Bounds, DisplayId, Pixels, PlatformDisplay};

/// The display chosen for the status window, with a label for the controls.
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayChoice {
    pub id: DisplayId,
    pub bounds: Bounds<Pixels>,
    pub label: String,
    /// Number of connected displays, with this one.
    pub display_count: usize,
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
        #[cfg(target_os = "linux")] layout: Option<&super::wayland::WaylandOutputLayout>,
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
            layer_shell,
            displays,
        }
    }

    pub(crate) fn count(&self) -> usize {
        self.displays.len()
    }

    /// Wrap after the last display. If the current display is unknown, advance from the first.
    /// A single display has no next one.
    pub(crate) fn next_display(&self, current: Option<DisplayId>) -> Option<DisplaySelector> {
        let index = current
            .and_then(|id| {
                self.displays
                    .iter()
                    .position(|(display, _)| display.id() == id)
            })
            .unwrap_or(0);
        (self.displays.len() > 1)
            .then(|| DisplaySelector::Number((index + 1) % self.displays.len() + 1))
    }

    /// Describe a connected display, with `detail` in its label.
    /// A single display needs no detail, because nothing else could be meant.
    pub(crate) fn describe_display(&self, id: DisplayId, detail: &str) -> Option<DisplayChoice> {
        let (index, (_, bounds)) = self
            .displays
            .iter()
            .enumerate()
            .find(|(_, (entry, _))| entry.id() == id)?;
        let count = self.displays.len();
        let mut label = format!("Display {} of {count}", index + 1);
        if count > 1 {
            label.push_str(&format!(" ({detail})"));
        }
        Some(DisplayChoice {
            id,
            bounds: *bounds,
            label,
            display_count: count,
            layer_shell: self.layer_shell,
        })
    }

    pub(crate) fn choose(&self, selector: DisplaySelector, cx: &App) -> Option<DisplayChoice> {
        let displays = &self.displays;
        let choice = |id, detail: &str| self.describe_display(id, detail);
        #[cfg(target_os = "windows")]
        if selector == DisplaySelector::Auto
            && let Some((display, detail)) = super::display_windows::find_physical_windows_display(
                displays.iter().map(|(display, _)| display),
                cx.primary_display().map(|display| display.id()),
            )
        {
            return choice(display.id(), &detail);
        }

        match selector {
            DisplaySelector::Last => choice(displays.last()?.0.id(), "last"),
            DisplaySelector::Number(number) => choice(
                displays
                    .get(number - 1)
                    .or_else(|| displays.first())?
                    .0
                    .id(),
                "selected",
            ),
            DisplaySelector::Primary | DisplaySelector::Auto => {
                // GPUI on Wayland reports no primary display.
                if let Some(primary) = cx.primary_display()
                    && let Some(choice) = choice(primary.id(), "primary")
                {
                    return Some(choice);
                }
                choice(displays.first()?.0.id(), "first display")
            }
        }
    }
}
