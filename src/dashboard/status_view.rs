//! Status view: the full-screen GPUI layout for the status display.
//!
//! The root view draws the wallpaper, the clock, the alerts, and the window
//! controls. Each feed panel is a cached child view (see `status_panel`), so
//! a root redraw for the clock reuses the panels as they are.

mod agent_panel;
mod status_feed_expansion;
mod status_slideshow_swipe;
mod status_toolbar;
mod status_update_view;
mod status_view_layout;
mod status_wallpaper_view;

use chrono::TimeZone as _;
use gpui::{
    App, AppContext as _, Bounds, Context, Entity, EntityId, FocusHandle, IntoElement, KeyBinding,
    Pixels, Render, Subscription, WeakEntity, Window, actions, div, prelude::*, relative,
};
use time::{OffsetDateTime, UtcOffset};

use crate::{
    metrics::{StatusBoard, StatusCollector},
    platform::{
        IdlePowerState, LocalBatteryStatus, StatusPower, StatusPresence,
        status_update::finish_app_update,
    },
    status_fonts::STATUS_MONO_FONT_FAMILY,
    status_startup::{StartupMilestone, log_startup_milestone},
    wallpaper::{StatusCarousel, StatusPicker, StatusStyle},
};

use super::{
    quit_status_display,
    status_btop::{BtopWindowClosed, BtopWindowView},
    status_format::status_clock_text_valid_for,
    status_panel::{CardedTailnetDevices, FeedBtopRequested, FeedDetailsClosed, FeedPanelView},
    status_redraw::StatusRedrawTimer,
    status_release_check::StatusReleaseCheck,
    status_theme::{Scale, StatusLayout, StatusTheme},
    status_window::StatusDisplayApp,
};
use status_feed_expansion::FeedExpansions;
use status_slideshow_swipe::{IncomingPanels, SlideshowSwipe};
use status_update_view::{StatusUpdateDialog, UpdateDialogFocus};
use status_wallpaper_view::{PickerSession, StatusWallpaper, WallpaperPreview};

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
        ToggleAgentUsage,
        ToggleUsagePin,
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
        KeyBinding::new("p", ToggleUsagePin, context),
        KeyBinding::new("d", NextStatusDisplay, context),
        KeyBinding::new("ctrl-q", QuitStatusDisplay, context),
        KeyBinding::new("cmd-q", QuitStatusDisplay, context),
    ]);
}

/// Per-window settings of the status view, with the app's shared power controls.
pub struct StatusViewSettings {
    /// One background release check shared by each status window.
    pub(super) release_check: Entity<StatusReleaseCheck>,
    /// Display description, such as `Display 1 of 2 (primary)`.
    pub display_label: String,
    /// The window is a Wayland layer-shell surface that covers its display.
    /// It is fullscreen, though the platform window does not say so.
    pub layer_fullscreen: bool,
    /// Whether a replacement app can connect to this graphical session.
    pub can_relaunch: bool,
    /// Stay awake and camera sleep idle inhibition.
    pub power: Entity<StatusPower>,
    /// Camera sleep from the Settings menu.
    pub presence: Entity<StatusPresence>,
}

/// Status view: clock, alerts, host panels, services, disks, and tailnet.
pub struct StatusView {
    board: Entity<StatusBoard>,
    carousel: Entity<StatusCarousel>,
    controller: WeakEntity<StatusDisplayApp>,
    settings: StatusViewSettings,
    focus_handle: FocusHandle,
    /// One panel view for each feed, in feed order.
    panels: Vec<Entity<FeedPanelView>>,
    /// Devices with a host card. The tailnet panel leaves them out.
    carded: CardedTailnetDevices,
    wallpaper: StatusWallpaper,
    picker: Option<PickerSession>,
    preview: Option<WallpaperPreview>,
    preview_error: Option<String>,
    /// Expanded feed cards, at most one in each expansion group.
    details: FeedExpansions<FeedDetailsSession>,
    btop: Option<BtopSession>,
    agents: Option<agent_panel::AgentPanel>,
    pointer_pressed: bool,
    swipe: Option<SlideshowSwipe>,
    incoming_panels: Option<IncomingPanels>,
    /// A swipe moved the pointer since the last press, so its release is not a tap.
    swipe_consumed: bool,
    toolbar_hovered: bool,
    toolbar_bounds: Option<Bounds<Pixels>>,
    refresh_controls_hovered: bool,
    battery: Entity<LocalBatteryStatus>,
    first_frame_requested: bool,
    refresh_failed: bool,
    show_release_result: bool,
    update_dialog: Option<StatusUpdateDialog>,
    update_focus: UpdateDialogFocus,
    redraw: StatusRedrawTimer,
    _subscriptions: Vec<Subscription>,
    window_subscriptions: [Subscription; 2],
}

struct FeedDetailsSession {
    panel: Entity<FeedPanelView>,
    incoming: Option<(crate::wallpaper::WallpaperId, Entity<FeedPanelView>)>,
    _close: Subscription,
    _btop: Subscription,
}

struct BtopSession {
    view: Entity<BtopWindowView>,
    _close: Subscription,
}

impl StatusView {
    pub fn new_status_view(
        settings: StatusViewSettings,
        board: Entity<StatusBoard>,
        carousel: Entity<StatusCarousel>,
        controller: WeakEntity<StatusDisplayApp>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        // The board emits events and does not notify, so the root view draws
        // again only for its own changes and for panel changes.
        let battery = cx.new(LocalBatteryStatus::new_local_battery_status);
        let subscriptions = vec![
            cx.observe(&settings.power, |_, _, cx| cx.notify()),
            cx.observe(&settings.release_check, Self::release_check_finished),
        ];
        let mut view = Self {
            board,
            carousel,
            controller,
            settings,
            focus_handle,
            panels: Vec::new(),
            carded: CardedTailnetDevices::default(),
            wallpaper: StatusWallpaper::default(),
            picker: None,
            preview: None,
            preview_error: None,
            details: FeedExpansions::default(),
            btop: None,
            agents: None,
            pointer_pressed: false,
            swipe: None,
            incoming_panels: None,
            swipe_consumed: false,
            toolbar_hovered: false,
            toolbar_bounds: None,
            refresh_controls_hovered: false,
            battery,
            first_frame_requested: false,
            refresh_failed: false,
            show_release_result: false,
            update_dialog: StatusUpdateDialog::relaunch_progress(cx),
            update_focus: UpdateDialogFocus::new(cx),
            redraw: StatusRedrawTimer::default(),
            _subscriptions: subscriptions,
            window_subscriptions: Self::observe_status_window(window, cx),
        };
        view.rebuild_feed_panels(cx);
        view
    }

    fn observe_status_window(window: &mut Window, cx: &mut Context<Self>) -> [Subscription; 2] {
        let view = cx.weak_entity();
        [
            window.observe_window_visibility(move |_, window, cx| {
                if let Err(error) = view.update(cx, |view, cx| {
                    if !window.is_visible() {
                        view.pointer_pressed = false;
                        view.swipe = None;
                    }
                    cx.notify();
                }) {
                    log::debug!("status window closed: {error:#}");
                }
            }),
            cx.observe_window_activation(window, |view, window, cx| {
                if !window.is_window_active() {
                    view.pointer_pressed = false;
                    view.swipe = None;
                    view.refresh_controls_hovered = false;
                }
                cx.notify();
            }),
        ]
    }

    /// Show the output label for the current dashboard.
    pub(super) fn update_display_label(&mut self, label: &str, cx: &mut Context<Self>) {
        if self.settings.display_label != label {
            self.settings.display_label = label.to_owned();
            cx.notify();
        }
    }

    /// Attach the current dashboard to a replacement window without resetting its panels.
    pub(super) fn reattach_status_window(
        &mut self,
        layer_fullscreen: bool,
        focus: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.layer_fullscreen = layer_fullscreen;
        self.window_subscriptions = Self::observe_status_window(window, cx);
        self.pointer_pressed = false;
        self.swipe = None;
        self.swipe_consumed = false;
        self.toolbar_hovered = false;
        self.toolbar_bounds = None;
        self.refresh_controls_hovered = false;
        for (index, details) in self.details.indexed_sessions_mut() {
            details._btop = Self::subscribe_status_btop(index, &details.panel, window, cx);
        }
        self.reattach_picker_events(window, cx);
        focus
            .as_ref()
            .unwrap_or(&self.focus_handle)
            .focus(window, cx);
        cx.notify();
    }

    fn rebuild_feed_panels(&mut self, cx: &mut Context<Self>) {
        let feeds = self.board.read(cx).status_feeds();
        self.carded = CardedTailnetDevices::from_status_feeds(feeds);
        self.panels = (0..feeds.len())
            .map(|index| self.create_feed_panel(index, self.wallpaper.style, cx))
            .collect();
    }

    fn create_feed_panel(
        &self,
        index: usize,
        style: StatusStyle,
        cx: &mut Context<Self>,
    ) -> Entity<FeedPanelView> {
        let battery = self.feed_battery(index, cx);
        cx.new(|cx| {
            FeedPanelView::new_feed_panel(
                self.board.clone(),
                index,
                style,
                self.carded.clone(),
                battery,
                cx,
            )
        })
    }

    fn feed_battery(&self, index: usize, cx: &App) -> Option<Entity<LocalBatteryStatus>> {
        matches!(
            self.board.read(cx).status_feeds()[index].spec.collector,
            StatusCollector::Local(_)
        )
        .then(|| self.battery.clone())
    }

    fn toggle_keep_awake(&mut self, cx: &mut Context<Self>) {
        let keep_awake = matches!(
            self.settings.power.read(cx).idle_power_state(),
            IdlePowerState::Off | IdlePowerState::Failed
        );
        self.settings
            .power
            .update(cx, |power, cx| power.set_keep_awake(keep_awake, cx));
    }

    fn open_feed_details(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(group) = self
            .board
            .read(cx)
            .status_feeds()
            .get(index)
            .and_then(|feed| feed.spec.collector.feed_expansion_group())
        else {
            return;
        };
        let board = self.board.clone();
        let battery = self.feed_battery(index, cx);
        let panel = cx.new(|cx| {
            FeedPanelView::new_expanded_panel(board, index, self.wallpaper.style, battery, cx)
        });
        let close = cx.subscribe(&panel, move |view, _, _: &FeedDetailsClosed, cx| {
            if !view.swipe_consumed && !view.swipe_in_motion() {
                view.details.collapse_feed_card(index);
                cx.notify();
            }
        });
        let btop = Self::subscribe_status_btop(index, &panel, window, cx);
        self.details.expand_feed_card(
            index,
            group,
            FeedDetailsSession {
                panel,
                incoming: None,
                _close: close,
                _btop: btop,
            },
        );
        cx.notify();
    }

    fn subscribe_status_btop(
        index: usize,
        panel: &Entity<FeedPanelView>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(
            panel,
            window,
            move |view, _, _: &FeedBtopRequested, window, cx| {
                if !view.swipe_consumed && !view.swipe_in_motion() {
                    view.open_btop_window(index, window, cx);
                }
            },
        )
    }

    /// Opens the btop window of a host, or brings an open one to that host.
    fn open_btop_window(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .btop
            .as_ref()
            .is_some_and(|btop| btop.view.read(cx).btop_feed_index() == index)
        {
            return;
        }
        let board = self.board.clone();
        let style = self.wallpaper.style;
        let view = cx.new(|cx| BtopWindowView::new_btop_window(board, index, style, window, cx));
        let close = cx.subscribe(&view, |view, _, _: &BtopWindowClosed, cx| {
            view.btop = None;
            cx.notify();
        });
        self.btop = Some(BtopSession {
            view,
            _close: close,
        });
        cx.notify();
    }

    /// Whether the status window covers its display, as a fullscreen
    /// window or as a layer-shell surface.
    pub(crate) fn status_is_fullscreen(&self, window: &Window) -> bool {
        self.settings.layer_fullscreen || window.is_fullscreen()
    }

    fn wallpaper_browse_pending(&self, cx: &App) -> bool {
        self.controller
            .read_with(cx, |controller, _| controller.wallpaper_browse_pending())
            .unwrap_or(false)
    }

    fn toggle_fullscreen(
        &mut self,
        _: &ToggleFullscreen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.wallpaper_browse_pending(cx) {
            return;
        }
        // A layer-shell surface cannot become a normal window, and a Wayland
        // toplevel cannot choose its fullscreen output. The app opens a new
        // status window in place of this one on the chosen display.
        let reopen = self.settings.layer_fullscreen
            || (!window.is_fullscreen() && cx.compositor_name() == "Wayland");
        if !reopen {
            window.toggle_fullscreen();
            cx.notify();
            return;
        }
        self.replace_wayland_window(!self.status_is_fullscreen(window), None, window, cx);
    }

    fn replace_wayland_window(
        &self,
        fullscreen: bool,
        browse: Option<(WeakEntity<StatusPicker>, EntityId)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let controller = self.controller.clone();
        let view = cx.entity();
        let focus = window.focused(cx);
        window.defer(cx, move |window, cx| {
            match controller.update(cx, |controller, cx| {
                controller.reopen_status_window(fullscreen, view, focus, cx)
            }) {
                Ok(true) => {
                    window.remove_window();
                    if let Some((picker, form)) = browse {
                        // Start the portal after GPUI drops the old layer surface.
                        cx.defer(move |cx| {
                            if let Err(error) = controller
                                .update(cx, |app, cx| app.browse_wallpaper_file(picker, form, cx))
                            {
                                log::debug!("cannot start the wallpaper chooser: {error:#}");
                            }
                        });
                    }
                }
                Ok(false) if fullscreen => window.toggle_fullscreen(),
                Ok(false) => {
                    if let Some((picker, _)) = browse {
                        let _ = picker.update(cx, |picker, cx| {
                            picker.set_save_error(
                                Some(
                                    "Could not open the file chooser. Enter the image path.".into(),
                                ),
                                cx,
                            )
                        });
                    }
                }
                Err(error) => log::debug!("status display closed: {error:#}"),
            }
        });
    }

    fn exit_fullscreen(&mut self, _: &ExitFullscreen, window: &mut Window, cx: &mut Context<Self>) {
        if self.update_dialog.is_some() {
            self.close_update_dialog(cx);
        } else if self.preview.is_some() {
            self.cancel_preview(window, cx);
        } else if self.picker.is_some() {
            self.close_picker(window, cx);
        } else if self.agents_expanded() {
            self.agents = None;
            cx.notify();
        } else if self.btop.take().is_some() || self.agents.take().is_some() {
            cx.notify();
        } else if !self.details.is_empty() {
            self.details.collapse_all_feed_cards();
            cx.notify();
        } else if self.status_is_fullscreen(window) {
            self.toggle_fullscreen(&ToggleFullscreen, window, cx);
        }
    }

    fn quit(&mut self, _: &QuitStatusDisplay, _: &mut Window, cx: &mut Context<Self>) {
        quit_status_display(cx);
    }

    fn refresh(&mut self, _: &RefreshStatus, _: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self
            .controller
            .update(cx, |controller, cx| controller.refresh_status_profile(cx))
        {
            log::debug!("status display closed before refresh: {error:#}");
        }
    }

    /// Apply a validated profile to the running dashboard.
    pub fn apply_status_profile(
        &mut self,
        board: Option<Entity<StatusBoard>>,
        presets_changed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(board) = board {
            self.board = board;
            self.details.collapse_all_feed_cards();
            self.btop = None;
            self.incoming_panels = None;
            self.rebuild_feed_panels(cx);
        }
        if presets_changed {
            self.swipe = None;
            self.incoming_panels = None;
            self.reload_preset_wallpapers(window, cx);
        }
        self.refresh_failed = false;
        cx.notify();
    }

    /// Indicate that refreshing the configuration failed.
    pub fn show_refresh_error(&mut self, cx: &mut Context<Self>) {
        self.refresh_failed = true;
        cx.notify();
    }

    fn next_display(&mut self, _: &NextStatusDisplay, _: &mut Window, cx: &mut Context<Self>) {
        self.controller
            .update(cx, |controller, cx| controller.cycle_status_display(cx))
            .ok();
    }
}

impl Render for StatusView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.first_frame_requested {
            // GPUI runs next-frame callbacks at the start of the frame after
            // this one, so the logged time is at most one refresh late.
            self.first_frame_requested = true;
            log_startup_milestone(StartupMilestone::FirstViewBuilt);
            let view = cx.weak_entity();
            window.on_next_frame(move |_, cx| {
                log_startup_milestone(StartupMilestone::FirstFramePresented);
                if let Some(error) = finish_app_update() {
                    let _ = view.update(cx, |view, cx| {
                        view.update_dialog =
                            Some(StatusUpdateDialog::Notice("Update failed", Some(error)));
                        cx.notify();
                    });
                }
            });
        }
        self.sync_update_dialog_focus(window, cx);
        let modal = self.picker.is_some() || self.update_dialog.is_some() || self.agents_expanded();
        let slideshow_taps = !modal && self.carousel.read(cx).playing_playlist().is_some();
        if !slideshow_taps {
            self.swipe = None;
            self.pointer_pressed = false;
            self.swipe_consumed = false;
        }
        self.finish_swipe(window, cx);
        self.update_wallpaper(window, cx);
        self.warm_slideshow(window, cx);
        self.update_slideshow(window, cx);
        self.prepare_incoming_panels(window, cx);
        let layout = StatusLayout::from_status_window(window);
        let s: Scale = &|value| layout.scale(value);
        let now = OffsetDateTime::now_utc();
        let offset = chrono::Local
            .timestamp_opt(now.unix_timestamp(), now.nanosecond())
            .single()
            .and_then(|local| UtcOffset::from_whole_seconds(local.offset().local_minus_utc()).ok())
            .unwrap_or(UtcOffset::UTC);
        let now = now.to_offset(offset);
        self.redraw.redraw_after(status_clock_text_valid_for(now));

        let style = self.wallpaper.style;
        let theme = StatusTheme(style.palette);
        let toolbar_present = !modal || self.preview.is_some();
        if !toolbar_present {
            self.toolbar_hovered = false;
            self.toolbar_bounds = None;
        }
        let show_window_controls = self.preview.is_some()
            || !modal && self.details.is_empty() && !self.automatic_slide_in_motion();
        if !show_window_controls {
            self.refresh_controls_hovered = false;
        }
        let root = div()
            .id("status-root")
            .when(self.picker.is_none() || self.preview.is_some(), |root| {
                root.key_context(STATUS_VIEW_KEY_CONTEXT)
            })
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::toggle_fullscreen))
            .on_action(cx.listener(Self::exit_fullscreen))
            .on_action(cx.listener(Self::quit))
            .on_action(cx.listener(Self::refresh))
            .on_action(cx.listener(Self::next_display))
            .on_action(cx.listener(Self::toggle_agent_usage))
            .on_action(cx.listener(Self::toggle_usage_pin))
            .relative()
            .size_full()
            .bg(theme.background())
            .font_family(STATUS_MONO_FONT_FAMILY)
            .line_height(relative(1.25))
            .text_color(theme.text())
            .when(slideshow_taps, |root| {
                root.child(self.slideshow_side_hitbox(layout, false, cx))
                    .child(self.slideshow_side_hitbox(layout, true, cx))
            })
            .child(self.slideshow_pages(window, layout, now, cx))
            .when(slideshow_taps, |root| {
                root.child(self.slideshow_drag_surface(cx))
            })
            .when(toolbar_present, |root| {
                root.child(self.status_toolbar(s, theme, window, show_window_controls, cx))
            })
            .children(
                self.btop
                    .as_ref()
                    .filter(|_| !modal)
                    .map(|btop| btop.view.clone()),
            )
            .when(self.agent_usage_available(), |root| {
                root.children(self.agents.as_ref().map(|panel| panel.render(cx)))
            })
            .children(
                self.picker
                    .as_ref()
                    .and_then(|picker| self.preview.is_none().then(|| picker.view.clone())),
            )
            .children(
                self.preview
                    .as_ref()
                    .map(|preview| self.wallpaper_preview_bar(s, theme, preview, cx)),
            )
            .children(
                self.update_dialog
                    .as_ref()
                    .map(|dialog| self.render_update_dialog(dialog, cx)),
            );
        self.redraw.schedule_status_redraw(cx);
        root
    }
}
