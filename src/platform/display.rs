//! Status display selection: which GPUI display shows the status window.

use std::{num::NonZeroUsize, rc::Rc, str::FromStr};

use gpui::{App, Bounds, DisplayId, Pixels, PlatformDisplay};
use serde::{Deserialize, Serialize, de::value};

/// Display selector from the configuration or the command line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(
    rename_all = "lowercase",
    expecting = r#"expected "last", "auto", "primary" or a number from 1"#
)]
pub enum DisplaySelector {
    /// The highest-numbered display.
    Last,
    /// Prefer a physical display on Windows. Otherwise use the primary display
    /// or fall back to the first display.
    Auto,
    /// The display that the operating system reports as primary.
    Primary,
    /// A display number in left-to-right, top-to-bottom order.
    #[serde(untagged)]
    Number(NonZeroUsize),
}

impl FromStr for DisplaySelector {
    type Err = String;

    /// On the command line, a number is text too.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if let Ok(number) = text.parse() {
            return Ok(Self::Number(number));
        }
        Self::deserialize(value::StrDeserializer::<value::Error>::new(text)).map_err(|_| {
            format!(
                "invalid display selector `{text}`: use last, auto, primary, or a number from 1"
            )
        })
    }
}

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

/// Displays in left-to-right, top-to-bottom order, with their bounds in
/// compositor coordinates.
pub(crate) struct StatusDisplays {
    displays: Vec<(Rc<dyn PlatformDisplay>, Bounds<Pixels>)>,
    layer_shell: bool,
}

impl StatusDisplays {
    pub(crate) fn read(
        cx: &App,
        #[cfg(target_os = "linux")] layout: Option<&super::wayland::WaylandOutputLayout>,
    ) -> Self {
        let bounds = |display: &Rc<dyn PlatformDisplay>| {
            #[cfg(target_os = "linux")]
            if let (Some(layout), Ok(id)) = (layout, display.uuid())
                && let Some(bounds) = layout.bounds.get(&id)
            {
                return *bounds;
            }
            display.bounds()
        };
        let mut displays: Vec<_> = cx
            .displays()
            .into_iter()
            .map(|display| (display.clone(), bounds(&display)))
            .collect();
        displays.sort_by(|(_, a), (_, b)| {
            let (a, b) = (a.origin.map(f32::from), b.origin.map(f32::from));
            a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y))
        });
        Self {
            displays,
            #[cfg(target_os = "linux")]
            layer_shell: layout.is_some_and(|layout| layout.layer_shell),
            #[cfg(not(target_os = "linux"))]
            layer_shell: false,
        }
    }

    pub(crate) fn count(&self) -> usize {
        self.displays.len()
    }

    fn index_of(&self, id: DisplayId) -> Option<usize> {
        self.displays
            .iter()
            .position(|(display, _)| display.id() == id)
    }

    /// Wrap after the last display. If the current display is unknown, advance from the first.
    /// A single display has no next one.
    pub(crate) fn next_display(&self, current: Option<DisplayId>) -> Option<DisplaySelector> {
        let index = current.and_then(|id| self.index_of(id)).unwrap_or(0);
        let next = NonZeroUsize::MIN.saturating_add((index + 1) % self.count().max(1));
        (self.count() > 1).then_some(DisplaySelector::Number(next))
    }

    /// Describe a connected display, with `detail` in its label.
    /// A single display needs no detail, because nothing else could be meant.
    pub(crate) fn describe_display(&self, id: DisplayId, detail: &str) -> Option<DisplayChoice> {
        let index = self.index_of(id)?;
        let count = self.count();
        let label = format!("Display {} of {count}", index + 1);
        Some(DisplayChoice {
            id,
            bounds: self.displays[index].1,
            label: if count > 1 {
                format!("{label} ({detail})")
            } else {
                label
            },
            display_count: count,
            layer_shell: self.layer_shell,
        })
    }

    pub(crate) fn choose(&self, selector: DisplaySelector, cx: &App) -> Option<DisplayChoice> {
        #[cfg(target_os = "windows")]
        if selector == DisplaySelector::Auto
            && let Some((id, detail)) = super::display_windows::find_physical_windows_display(cx)
        {
            return self.describe_display(id, &detail);
        }
        let first = self.displays.first()?.0.id();
        let (id, detail) = match selector {
            DisplaySelector::Last => (self.displays.last()?.0.id(), "last"),
            DisplaySelector::Number(number) => {
                let numbered = self.displays.get(number.get() - 1);
                (numbered.map_or(first, |(it, _)| it.id()), "selected")
            }
            // GPUI on Wayland reports no primary display.
            DisplaySelector::Primary | DisplaySelector::Auto => cx
                .primary_display()
                .filter(|primary| self.index_of(primary.id()).is_some())
                .map_or((first, "first display"), |it| (it.id(), "primary")),
        };
        self.describe_display(id, detail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_display_selectors() {
        assert_eq!("last".parse(), Ok(DisplaySelector::Last));
        assert_eq!("auto".parse(), Ok(DisplaySelector::Auto));
        assert_eq!("primary".parse(), Ok(DisplaySelector::Primary));
        let second = NonZeroUsize::new(2).unwrap();
        assert_eq!("2".parse(), Ok(DisplaySelector::Number(second)));
        for wrong in ["0", "-1", "left", ""] {
            assert!(wrong.parse::<DisplaySelector>().is_err(), "{wrong}");
        }
    }
}
