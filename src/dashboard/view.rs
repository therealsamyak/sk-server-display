//! Status view: the full-screen GPUI layout for the status display.
//!
//! The root view draws the wallpaper, the clock, the alerts, and the window
//! controls. Each feed panel is a cached child view (see `panel`), so
//! a root redraw for the clock reuses the panels as they are.

mod cards;
mod gesture;
mod layout;
mod pages;
mod settings;
mod t3_code_window;
mod toolbar;
mod update_dialog;

use chrono::TimeZone as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, IntoElement, KeyBinding,
    Pixels, Point, Render, Subscription, Task, WeakEntity, Window, actions, div, prelude::*,
    relative,
};
use time::{OffsetDateTime, UtcOffset};

use self::{
    gesture::Gesture,
    pages::{Page, WallpaperImages},
    settings::OpenSettings,
    t3_code_window::T3Code,
    update_dialog::UpdateDialogFocus,
};
use super::{
    btop::BtopWindowView,
    format::status_clock_text_valid_for,
    panel::CardedTailnetDevices,
    redraw::StatusRedrawTimer,
    t3_code::bind_t3_code_keys,
    theme::{Scale, StatusLayout, StatusTheme},
    window::{ConfigRead, DashboardParts, StatusDisplayApp},
};
use crate::{
    config::StatusConfig,
    fonts::STATUS_MONO_FONT_FAMILY,
    metrics::{FeedId, StatusCollector, StatusFeedUpdated},
    platform::{
        DisplayChoice, LocalBatteryStatus, keep_window_in_front, update::finish_app_update,
        window_is_fullscreen,
    },
    startup::{StartupMilestone, log_startup_milestone},
};

pub(super) use update_dialog::StatusUpdateDialog;

actions!(
    status_display,
    [
        /// Enters or leaves fullscreen on the status display.
        ToggleFullscreen,
        /// Leaves fullscreen and shows the status window as a normal window.
        ExitFullscreen,
        /// Quits the status display app.
        QuitStatusDisplay,
        /// Reloads the active configuration and polls its feeds.
        RefreshStatus,
        /// Moves the status window to the next display.
        NextStatusDisplay,
        /// Expands or collapses the coding agent usage card.
        ToggleAgentUsage,
    ]
);

const STATUS_VIEW_KEY_CONTEXT: &str = "StatusDisplay";

pub(crate) fn bind_status_keys(cx: &mut App) {
    let context = Some(STATUS_VIEW_KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("f11", ToggleFullscreen, context),
        KeyBinding::new("escape", ExitFullscreen, context),
        KeyBinding::new("r", RefreshStatus, context),
        KeyBinding::new("u", ToggleAgentUsage, context),
        KeyBinding::new("d", NextStatusDisplay, context),
        KeyBinding::new("ctrl-q", QuitStatusDisplay, context),
        KeyBinding::new("cmd-q", QuitStatusDisplay, context),
    ]);
    bind_t3_code_keys(cx);
}

/// Status view: clock, alerts, host panels, services, disks, and tailnet.
pub struct StatusView {
    parts: DashboardParts,
    app: WeakEntity<StatusDisplayApp>,
    /// Display description, such as `Display 1 of 2 (primary)`.
    display_label: String,
    /// Number of connected displays. With one, there is no other to select.
    display_count: usize,
    /// The window is a Wayland layer-shell surface that covers its display.
    /// It is fullscreen, though the platform window does not say so.
    pub(super) layer_fullscreen: bool,
    focus_handle: FocusHandle,
    page: Page,
    /// The page that a slide brings into view.
    incoming: Option<Page>,
    images: WallpaperImages,
    gesture: Gesture,
    last_pointer: Option<Point<Pixels>>,
    /// Feed whose expanded card comes into view with the next frame.
    reveal: Option<FeedId>,
    /// Devices with a host card. The tailnet panel leaves them out.
    carded: CardedTailnetDevices,
    battery: Entity<LocalBatteryStatus>,
    settings: Option<OpenSettings>,
    dialog: Option<StatusUpdateDialog>,
    dialog_focus: UpdateDialogFocus,
    /// Waits for the release check that the user asked for.
    release_request: Option<Subscription>,
    btop: Option<(Entity<BtopWindowView>, Subscription)>,
    t3_code: T3Code,
    /// The window left fullscreen for a file dialog, and returns after it.
    left_fullscreen: bool,
    file_dialog: Task<()>,
    front: Option<KeptInFront>,
    toolbar_hovered: bool,
    redraw: StatusRedrawTimer,
    _subscriptions: [Subscription; 5],
    window_subscriptions: Option<[Subscription; 2]>,
}

/// The last fullscreen state of the window. A fullscreen window stays in front.
struct KeptInFront {
    fullscreen: bool,
    _task: Option<Task<()>>,
}

impl StatusView {
    pub(super) fn new(
        parts: DashboardParts,
        app: WeakEntity<StatusDisplayApp>,
        cx: &mut Context<Self>,
    ) -> Self {
        // The board emits events and does not notify, so the root view draws
        // again only for its own changes and for panel changes.
        let subscriptions = [
            cx.observe(&parts.power, |_, _, cx| cx.notify()),
            cx.observe(&parts.release_check, |_, _, cx| cx.notify()),
            cx.observe(&parts.system_update_check, |view, check, cx| {
                view.system_update_check_changed(&check, cx);
            }),
            cx.subscribe(&parts.board, |_, board, event: &StatusFeedUpdated, cx| {
                // The usage card shows only with usage.
                let feed = board.read(cx).status_feed(event.feed);
                if feed.is_some_and(|feed| matches!(feed.spec.collector, StatusCollector::Usage(_)))
                {
                    cx.notify();
                }
            }),
            cx.observe_keystrokes(|view, _, _, cx| view.wake_display(cx)),
        ];
        let mut view = Self {
            parts,
            app,
            display_label: String::new(),
            display_count: 0,
            layer_fullscreen: false,
            focus_handle: cx.focus_handle(),
            page: Page::default(),
            incoming: None,
            images: WallpaperImages::default(),
            gesture: Gesture::Idle,
            last_pointer: None,
            reveal: None,
            carded: CardedTailnetDevices::default(),
            battery: cx.new(LocalBatteryStatus::new),
            settings: None,
            dialog: None,
            dialog_focus: UpdateDialogFocus::new(cx),
            release_request: None,
            btop: None,
            t3_code: T3Code::Off,
            left_fullscreen: false,
            file_dialog: Task::ready(()),
            front: None,
            toolbar_hovered: false,
            redraw: StatusRedrawTimer::default(),
            _subscriptions: subscriptions,
            window_subscriptions: None,
        };
        view.update_feed_panels(cx);
        view.look_for_t3_code(cx);
        view
    }

    /// Runs `update` on the app after the current update of the view and its window.
    fn update_app(
        &self,
        cx: &mut Context<Self>,
        update: impl FnOnce(&mut StatusDisplayApp, &mut Context<StatusDisplayApp>) + 'static,
    ) {
        let app = self.app.clone();
        cx.defer(move |cx| {
            if let Err(error) = app.update(cx, update) {
                log::debug!("status display closed: {error:#}");
            }
        });
    }

    pub(super) fn show_display_label(&mut self, display: &DisplayChoice, cx: &mut Context<Self>) {
        if self.display_label != display.label {
            self.display_label.clone_from(&display.label);
            self.display_count = display.display_count;
            cx.notify();
        }
    }

    /// Moves the dashboard, as it is, to a new window.
    pub(super) fn attach_window(
        &mut self,
        focus: Option<&FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.front = None;
        self.gesture = Gesture::Idle;
        self.toolbar_hovered = false;
        self.window_subscriptions = Some([
            cx.observe_window_visibility(window, |view, _, window, cx| {
                if !window.is_visible() {
                    view.cancel_press(cx);
                }
                cx.notify();
            }),
            cx.observe_window_activation(window, |view, window, cx| {
                #[cfg(target_os = "macos")]
                crate::platform::update_cover_level(window);
                if !window.is_window_active() {
                    view.cancel_press(cx);
                }
                cx.notify();
            }),
        ]);
        focus.unwrap_or(&self.focus_handle).focus(window, cx);
        log_startup_milestone(StartupMilestone::FirstViewBuilt);
        // GPUI draws the first frame before it runs this, so the logged time is
        // at most one refresh late.
        cx.on_next_frame(window, |view, _, cx| {
            log_startup_milestone(StartupMilestone::FirstFramePresented);
            if let Some(error) = finish_app_update() {
                view.show_dialog(StatusUpdateDialog::Notice("Update failed", Some(error)), cx);
            }
        });
        cx.notify();
    }

    /// Whether the status window covers its display, as a fullscreen
    /// window or as a layer-shell surface.
    pub(super) fn is_fullscreen(&self, window: &Window) -> bool {
        self.layer_fullscreen || window_is_fullscreen(window)
    }

    fn set_fullscreen(&self, fullscreen: bool, cx: &mut Context<Self>) {
        self.update_app(cx, move |app, cx| app.set_fullscreen(fullscreen, cx));
    }

    /// Save one choice of the user in the configuration.
    fn change_config(
        &self,
        cx: &mut Context<Self>,
        change: impl Fn(&mut StatusConfig),
    ) -> anyhow::Result<()> {
        self.parts.carousel.update(cx, |carousel, _| {
            carousel.change_config(&|config| {
                change(config);
                Ok(())
            })
        })
    }

    /// Shows an edit of the configuration after the board took its feeds.
    pub(super) fn config_changed(
        &mut self,
        old: &StatusConfig,
        wallpapers_changed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.update_feed_panels(cx);
        if wallpapers_changed {
            self.reload_wallpapers();
        }
        self.show_config_in_settings(old, wallpapers_changed, window, cx);
        self.look_for_t3_code(cx);
        cx.notify();
    }

    /// Closes what covers the dashboard, one part at a time, then ends fullscreen.
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            self.close_dialog(cx);
        } else if self.preview().is_some() {
            self.cancel_preview(window, cx);
        } else if self.settings.is_some() {
            self.close_settings(window, cx);
        } else if self.btop.is_some() {
            self.btop = None;
        } else if !self.page.expanded.is_empty() {
            self.page.expanded.clear();
            self.incoming = None;
        } else {
            self.set_fullscreen(false, cx);
        }
        cx.notify();
    }

    /// Whether Settings or a dialog covers the dashboard.
    fn is_covered(&self) -> bool {
        self.settings.is_some() || self.dialog.is_some()
    }

    fn update_window_state(&mut self, window: &Window, cx: &mut Context<Self>) {
        let fullscreen = self.is_fullscreen(window);
        let shown = self.front.as_ref().is_some_and(|front| front.fullscreen);
        if shown != fullscreen {
            self.front = Some(KeptInFront {
                fullscreen,
                _task: keep_window_in_front(fullscreen, window, cx),
            });
        }
        if let Some(settings) = &self.settings {
            settings
                .picker
                .update(cx, |picker, _| picker.status_fullscreen = fullscreen);
        }
    }

    /// The windows and dialogs above the dashboard, from back to front.
    fn overlays(&self, s: Scale, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut overlays = Vec::new();
        if !self.is_covered() {
            overlays.extend(
                self.btop
                    .iter()
                    .map(|(btop, _)| btop.clone().into_any_element()),
            );
            overlays.extend(self.t3_code.shown().map(IntoElement::into_any_element));
        }
        if let Some(settings) = &self.settings {
            overlays.push(match &settings.preview {
                Some(preview) => self.preview_bar(s, preview, cx),
                None => settings.picker.clone().into_any_element(),
            });
        }
        overlays.extend(
            self.dialog
                .as_ref()
                .map(|dialog| self.render_dialog(dialog, cx)),
        );
        overlays
    }
}

/// The time now in the time zone of this computer.
fn local_time() -> OffsetDateTime {
    let now = OffsetDateTime::now_utc();
    let offset = chrono::Local
        .timestamp_opt(now.unix_timestamp(), now.nanosecond())
        .single()
        .and_then(|local| UtcOffset::from_whole_seconds(local.offset().local_minus_utc()).ok());
    now.to_offset(offset.unwrap_or(UtcOffset::UTC))
}

impl Render for StatusView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_dialog_focus(window, cx);
        self.finish_slide(window, cx);
        self.update_wallpaper(window, cx);
        self.start_automatic_slide(window, cx);
        let slide = self.slide_position(cx);
        self.prepare_incoming_page(slide.as_ref(), window, cx);
        self.update_listed_failures(cx);
        self.update_window_state(window, cx);
        let layout = StatusLayout::from_status_window(window);
        let s: Scale = &|value| layout.scale(value);
        let now = local_time();
        self.redraw.redraw_after(status_clock_text_valid_for(now));
        let covered = self.is_covered();
        let previewing = self.preview().is_some();
        let toolbar_shows = !covered || previewing;
        self.toolbar_hovered &= toolbar_shows;
        let reveal = self.reveal.take();
        let theme = StatusTheme(self.page.style.palette);
        let slideshow_plays = self.parts.carousel.read(cx).playing_playlist().is_some();
        let root = div()
            .id("status-root")
            .when(self.settings.is_none() || previewing, |root| {
                root.key_context(STATUS_VIEW_KEY_CONTEXT)
            })
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|view, _: &ToggleFullscreen, window, cx| {
                view.set_fullscreen(!view.is_fullscreen(window), cx);
            }))
            .on_action(cx.listener(|view, _: &ExitFullscreen, window, cx| view.escape(window, cx)))
            .on_action(cx.listener(|view, _: &QuitStatusDisplay, _, cx| {
                view.update_app(cx, StatusDisplayApp::quit);
            }))
            .on_action(cx.listener(|view, _: &RefreshStatus, _, cx| {
                view.update_app(cx, |app, cx| app.read_config(ConfigRead::Refresh, cx));
            }))
            .on_action(cx.listener(|view, _: &NextStatusDisplay, _, cx| {
                view.update_app(cx, StatusDisplayApp::cycle_status_display);
            }))
            .on_action(cx.listener(|view, _: &ToggleAgentUsage, window, cx| {
                view.toggle_agent_usage(window, cx);
            }))
            .relative()
            .size_full()
            .bg(theme.background())
            .font_family(STATUS_MONO_FONT_FAMILY)
            .line_height(relative(1.25))
            .text_color(theme.text())
            .child(Self::pointer_layer(cx))
            .when(slideshow_plays && !covered, |root| {
                root.child(self.slideshow_edge(layout, false, cx))
                    .child(self.slideshow_edge(layout, true, cx))
            })
            .child(self.slideshow_pages(slide.as_ref(), layout, now, reveal, cx))
            .when(toolbar_shows, |root| {
                let theme = self.toolbar_theme(slide.as_ref(), window, cx);
                root.child(self.toolbar(s, theme, window, cx))
            })
            .children(self.overlays(s, cx))
            .child(Self::pointer_release_layer(cx));
        self.redraw.schedule_status_redraw(cx);
        root
    }
}
