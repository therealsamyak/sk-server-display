//! The controls at the top. The display, Stay awake and the version show only
//! while the pointer is near them.

use gpui::{
    AnyElement, App, Context, HoverListenerMode, Pixels, TextRun, Window, div, font, prelude::*,
    px, relative,
};

use super::{
    StatusUpdateDialog, StatusView,
    layout::{
        CONTROL_HORIZONTAL_PADDING, CONTROL_TEXT_SIZE, SCREEN_PADDING, StatusControls,
        TOOLBAR_CONTROL_GAP, control_button_height,
    },
    t3_code_window::T3Code,
};
use crate::{
    dashboard::{
        elements::centered_row,
        theme::{Scale, StatusTheme},
        window::StatusDisplayApp,
    },
    fonts::STATUS_MONO_FONT_FAMILY,
    platform::IdlePowerState,
};

const TOOLBAR_HOVER_MARGIN: f32 = 12.;
const DISPLAY_SELECTOR_PADDING: f32 = 8.;
const VERSION_LABEL: &str = concat!("v", env!("CARGO_PKG_VERSION"));
const UPDATE_LABEL: &str = concat!("v", env!("CARGO_PKG_VERSION"), " ↑");
const SYSTEM_UPDATE_LABEL: &str = "System update";

/// Every label of the toolbar buttons that can show at any time. All buttons are as
/// wide as the widest one, so a change of these labels never shifts the toolbar. A
/// waiting system update can widen them.
const BUTTON_LABELS: &[&str] = &[
    keep_awake_label(IdlePowerState::Off),
    #[cfg(target_os = "linux")]
    keep_awake_label(IdlePowerState::Pending),
    keep_awake_label(IdlePowerState::Active),
    keep_awake_label(IdlePowerState::Failed),
    VERSION_LABEL,
    UPDATE_LABEL,
    "Settings",
    "T3 Code",
];
/// Buttons in the row: Stay awake, the version, T3 Code and Settings.
const BUTTON_COUNT: usize = 4;

const fn keep_awake_label(state: IdlePowerState) -> &'static str {
    match state {
        IdlePowerState::Off => "Stay awake",
        #[cfg(target_os = "linux")]
        IdlePowerState::Pending => "Starting…",
        IdlePowerState::Active => "Allow sleep",
        IdlePowerState::Failed => "Retry awake",
    }
}

/// Sizes that fit the controls in the window.
struct ToolbarFit {
    scale: f32,
    button_width: Pixels,
    selector_width: Pixels,
}

impl StatusView {
    /// The centered display selector uses half its width on each side of the window.
    fn fit_toolbar(&self, s: Scale, window: &Window, cx: &App) -> ToolbarFit {
        let text_width = |label: &str| {
            let run = TextRun {
                len: label.len(),
                font: font(STATUS_MONO_FONT_FAMILY),
                color: gpui::black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            window
                .text_system()
                .shape_line(label.to_owned().into(), s(CONTROL_TEXT_SIZE), &[run], None)
                .width()
                .ceil()
        };
        let system_update = self.system_update_waits(cx).then_some(SYSTEM_UPDATE_LABEL);
        let labels = BUTTON_LABELS.iter().copied().chain(system_update);
        let label_width = labels.map(text_width).max().unwrap_or_default();
        let button = label_width + s(2. * CONTROL_HORIZONTAL_PADDING);
        let selector = text_width(&self.display_label) + s(2. * DISPLAY_SELECTOR_PADDING);
        let desired = (button + s(TOOLBAR_CONTROL_GAP)) * BUTTON_COUNT + selector * 0.5;
        // The one-pixel borders and a pixel per button for layout rounding do not scale.
        let half_window = window.viewport_size().width * 0.5;
        let available = half_window - s(SCREEN_PADDING) - px(3.) * BUTTON_COUNT;
        let scale = (available / desired).clamp(0., 1.);
        ToolbarFit {
            scale,
            button_width: (button * scale).ceil() + px(2.),
            selector_width: selector * scale,
        }
    }

    pub(super) fn toolbar(
        &self,
        s: Scale,
        theme: StatusTheme,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let fit = self.fit_toolbar(s, window, cx);
        let control_scale = |value| s(value) * fit.scale;
        let controls = StatusControls {
            s: &control_scale,
            theme,
            button_width: Some(fit.button_width),
        };
        let button_height = control_button_height(&control_scale);
        let margin = s(TOOLBAR_HOVER_MARGIN);
        // It reaches the top and right window edges, so that a tap in the corner
        // shows the controls.
        let hover_area = div()
            .absolute()
            .top_0()
            .right_0()
            .w((window.viewport_size().width + fit.selector_width) * 0.5 + margin)
            .h(s(SCREEN_PADDING) + button_height + margin);
        let row = || centered_row().absolute().top(s(SCREEN_PADDING));
        div()
            .absolute()
            .inset_0()
            .child(self.reveal_controls_on(hover_area, cx))
            .when(self.toolbar_hovered, |toolbar| {
                let selector = self.display_selector(controls, button_height, cx);
                toolbar.child(row().left_0().right_0().justify_center().child(selector))
            })
            .child(
                row()
                    .right(s(SCREEN_PADDING))
                    .items_start()
                    .whitespace_nowrap()
                    .gap(control_scale(TOOLBAR_CONTROL_GAP))
                    .when(self.toolbar_hovered, |row| {
                        row.children(self.window_controls(controls, cx))
                    })
                    .children(self.permanent_controls(controls, cx)),
            )
            .into_any_element()
    }

    fn reveal_controls_on(&self, area: gpui::Div, cx: &Context<Self>) -> impl IntoElement {
        area.id("status-toolbar-hover")
            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
            .on_hover(cx.listener(|view, hovered: &bool, _, cx| {
                view.toolbar_hovered = *hovered;
                cx.notify();
            }))
            // On a touch screen, the tap that shows the controls must not also
            // change the slide below. The buttons handle their own presses. A
            // tall expanded card can reach this area and still needs its presses.
            .on_any_mouse_down(cx.listener(|view, _, _, cx| {
                if !view.toolbar_hovered || view.page.expanded.is_empty() {
                    cx.stop_propagation();
                }
                view.toolbar_hovered = true;
                cx.notify();
            }))
            .on_mouse_down_out(cx.listener(|view, _, _, cx| {
                if std::mem::take(&mut view.toolbar_hovered) {
                    cx.notify();
                }
            }))
    }

    /// Button that moves to the next display, or plain text when there is only one.
    fn display_selector(
        &self,
        controls: StatusControls,
        height: Pixels,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let label = controls
            .toolbar_label("control-display", DISPLAY_SELECTOR_PADDING)
            .min_h(height)
            .flex()
            .items_center()
            .whitespace_nowrap()
            .child(self.display_label.clone());
        if self.display_count < 2 {
            return label;
        }
        let text = controls.theme.text();
        label
            .cursor_pointer()
            .hover(move |style| style.text_color(text))
            .on_click(cx.listener(|view, _, _, cx| {
                view.update_app(cx, StatusDisplayApp::cycle_status_display);
            }))
    }

    /// Whether the System update button shows.
    pub(super) fn system_update_waits(&self, cx: &App) -> bool {
        let check = self.parts.system_update_check.read(cx);
        check.system_update_notice().is_some()
    }

    /// T3 Code and Settings, with a waiting system update below Settings. They
    /// stay visible without the pointer.
    fn permanent_controls(
        &self,
        controls: StatusControls,
        cx: &Context<Self>,
    ) -> impl Iterator<Item = AnyElement> {
        // A wallpaper preview hides the windows that these buttons open.
        let dashboard_shows = self.settings.is_none();
        let t3_code = (dashboard_shows && matches!(self.t3_code, T3Code::Ready(_))).then(|| {
            let open = cx.listener(|view, _, window, cx| view.open_t3_code(window, cx));
            controls.control_button("open-t3-code", "T3 Code", open)
        });
        let system_update = (dashboard_shows && self.system_update_waits(cx)).then(|| {
            let open = cx.listener(|view, _, _, cx| view.open_system_update_dialog(cx));
            let button = controls.control_button("open-system-update", SYSTEM_UPDATE_LABEL, open);
            let gap = (controls.s)(TOOLBAR_CONTROL_GAP);
            div()
                .absolute()
                .top(relative(1.))
                .mt(gap)
                .left_0()
                .child(button)
        });
        let open = cx.listener(|view, _, window, cx| view.open_settings(window, cx));
        let settings = div()
            .relative()
            .flex_none()
            .child(controls.control_button("open-settings", "Settings", open))
            .children(system_update);
        t3_code
            .map(IntoElement::into_any_element)
            .into_iter()
            .chain([settings.into_any_element()])
    }

    fn window_controls(
        &self,
        controls: StatusControls,
        cx: &Context<Self>,
    ) -> impl Iterator<Item = AnyElement> {
        let awake = keep_awake_label(self.parts.power.read(cx).idle_power_state());
        let toggle = cx.listener(|view, _, _, cx| view.toggle_keep_awake(cx));
        let awake = controls.control_button("control-keep-awake", awake, toggle);
        let release = self.parts.release_check.read(cx);
        let info = controls.theme.info();
        let version = release.checks_for_updates().then(|| {
            let check = cx.listener(|view, _, _, cx| view.check_for_updates(cx));
            if release.known_release_version().is_some() {
                controls
                    .control_button("control-update", UPDATE_LABEL, check)
                    .border_color(info.opacity(0.65))
                    .text_color(info)
            } else {
                controls.control_button("control-update", VERSION_LABEL, check)
            }
        });
        [Some(awake), version]
            .into_iter()
            .flatten()
            .map(IntoElement::into_any_element)
    }

    /// Save the stay awake choice, then apply it. Retry keeps the choice on.
    fn toggle_keep_awake(&mut self, cx: &mut Context<Self>) {
        let keep_awake = matches!(
            self.parts.power.read(cx).idle_power_state(),
            IdlePowerState::Off | IdlePowerState::Failed
        );
        match self.change_config(cx, |config| config.power.keep_awake = keep_awake) {
            Ok(()) => self
                .parts
                .power
                .update(cx, |power, cx| power.set_keep_awake(keep_awake, cx)),
            Err(error) => {
                let error = Some(format!("{error:#}"));
                self.show_dialog(
                    StatusUpdateDialog::Notice("Could not save Stay awake", error),
                    cx,
                );
            }
        }
    }
}
