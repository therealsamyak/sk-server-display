//! Status view: the full-screen GPUI layout for the status display.
//!
//! The root view draws the wallpaper, the clock, the alerts, and the window
//! controls. Each feed panel is a cached child view (see `panel`), so
//! a root redraw for the clock reuses the panels as they are.

mod background;
mod feed_expansion;
mod feeds;
mod fullscreen;
mod layout;
mod slideshow_swipe;
mod t3_code_button;
mod toolbar;
mod touch_scroll;
mod update_dialog;
mod wake_input;

use chrono::TimeZone as _;
use gpui::{
    App, AppContext as _, Bounds, Context, Entity, FocusHandle, IntoElement, KeyBinding, Pixels,
    Render, Subscription, Task, WeakEntity, Window, actions, div, prelude::*, relative,
};
use time::{OffsetDateTime, UtcOffset};

use crate::{
    config::StatusConfig,
    fonts::STATUS_MONO_FONT_FAMILY,
    metrics::StatusBoard,
    platform::{
        IdlePowerState, LocalBatteryStatus, StatusPower, StatusPresence, keep_window_in_front,
        update::finish_app_update,
    },
    startup::{StartupMilestone, log_startup_milestone},
    wallpaper::StatusCarousel,
};

use super::{
    btop::BtopWindowView,
    format::status_clock_text_valid_for,
    panel::{CardedTailnetDevices, FeedPanelView},
    quit_status_display,
    redraw::StatusRedrawTimer,
    release_check::StatusReleaseCheck,
    system_update_check::StatusSystemUpdateCheck,
    t3_code::{T3CodeFiles, T3CodeSession, bind_t3_code_keys},
    theme::{Scale, StatusLayout, StatusTheme},
    window::StatusDisplayApp,
};
use background::{PickerSession, StatusWallpaper, WallpaperPreview};
use feed_expansion::FeedExpansions;
use slideshow_swipe::{CardStacks, IncomingPanels, SlideshowSwipe};
use touch_scroll::TouchScroll;
use update_dialog::{StatusUpdateDialog, UpdateDialogFocus};
use wake_input::WakePointer;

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

/// Per-window settings of the status view, with the app's shared power controls.
pub struct StatusViewSettings {
    /// One background release check shared by each status window.
    pub(super) release_check: Entity<StatusReleaseCheck>,
    /// One repeated system update check shared by each status window.
    pub(super) system_update_check: Entity<StatusSystemUpdateCheck>,
    /// Display description, such as `Display 1 of 2 (primary)`.
    pub display_label: String,
    /// Number of connected displays. With one, there is no other to select.
    pub display_count: usize,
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
    t3_code: Option<T3CodeSession>,
    t3_code_files: T3CodeFiles,
    /// T3 Code can open on this computer, and the configuration has it on.
    t3_code_usable: bool,
    t3_code_check: Option<Task<()>>,
    pointer_pressed: bool,
    touch_scroll: TouchScroll,
    wake_pointer: WakePointer,
    card_stacks: CardStacks,
    swipe: Option<SlideshowSwipe>,
    incoming_panels: Option<IncomingPanels>,
    /// A swipe moved the pointer since the last press, so its release is not a tap.
    swipe_consumed: bool,
    /// The window is fullscreen, so it stays in front of other windows.
    kept_in_front: bool,
    front_task: Option<Task<()>>,
    toolbar_hovered: bool,
    toolbar_bounds: Option<Bounds<Pixels>>,
    battery: Entity<LocalBatteryStatus>,
    first_frame_requested: bool,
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
    pub fn new(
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
        let battery = cx.new(LocalBatteryStatus::new);
        let subscriptions = vec![
            cx.observe(&settings.power, |_, _, cx| cx.notify()),
            cx.observe(&settings.release_check, Self::release_check_finished),
            cx.subscribe(&board, Self::usage_feed_updated),
            cx.observe(
                &settings.system_update_check,
                Self::system_update_check_changed,
            ),
            Self::observe_wake_keys(cx),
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
            t3_code: None,
            t3_code_files: T3CodeFiles::default(),
            t3_code_usable: false,
            t3_code_check: None,
            pointer_pressed: false,
            touch_scroll: TouchScroll::default(),
            wake_pointer: WakePointer::default(),
            card_stacks: CardStacks::default(),
            swipe: None,
            incoming_panels: None,
            swipe_consumed: false,
            kept_in_front: false,
            front_task: None,
            toolbar_hovered: false,
            toolbar_bounds: None,
            battery,
            first_frame_requested: false,
            show_release_result: false,
            update_dialog: StatusUpdateDialog::relaunch_progress(cx),
            update_focus: UpdateDialogFocus::new(cx),
            redraw: StatusRedrawTimer::default(),
            _subscriptions: subscriptions,
            window_subscriptions: Self::observe_status_window(window, cx),
        };
        view.update_feed_panels(cx);
        view.update_t3_code_button(cx);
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
                }
                #[cfg(target_os = "macos")]
                crate::platform::update_cover_level(window);
                cx.notify();
            }),
        ]
    }

    /// Show the output label for the current dashboard.
    pub(super) fn update_display_label(
        &mut self,
        label: &str,
        display_count: usize,
        cx: &mut Context<Self>,
    ) {
        if self.settings.display_label != label || self.settings.display_count != display_count {
            self.settings.display_label = label.to_owned();
            self.settings.display_count = display_count;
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
        self.kept_in_front = false;
        self.front_task = None;
        self.window_subscriptions = Self::observe_status_window(window, cx);
        self.pointer_pressed = false;
        self.touch_scroll.reset();
        self.swipe = None;
        self.swipe_consumed = false;
        self.toolbar_hovered = false;
        self.toolbar_bounds = None;
        for (feed, details) in self.details.feed_sessions_mut() {
            details._btop = Self::subscribe_status_btop(feed, &details.panel, window, cx);
        }
        self.reattach_picker_events(window, cx);
        focus
            .as_ref()
            .unwrap_or(&self.focus_handle)
            .focus(window, cx);
        cx.notify();
    }

    /// Save one choice of the user in the configuration.
    fn change_config(
        &self,
        cx: &mut Context<Self>,
        change: impl Fn(&mut StatusConfig),
    ) -> anyhow::Result<()> {
        self.carousel.update(cx, |carousel, _| {
            carousel.change_config(&|config| {
                change(config);
                Ok(())
            })
        })
    }

    /// Save the stay awake choice, then apply it. Retry keeps the choice on.
    fn toggle_keep_awake(&mut self, cx: &mut Context<Self>) {
        let keep_awake = matches!(
            self.settings.power.read(cx).idle_power_state(),
            IdlePowerState::Off | IdlePowerState::Failed
        );
        match self.change_config(cx, |config| config.power.keep_awake = keep_awake) {
            Ok(()) => self
                .settings
                .power
                .update(cx, |power, cx| power.set_keep_awake(keep_awake, cx)),
            Err(error) => {
                self.update_dialog = Some(StatusUpdateDialog::Notice(
                    "Could not save Stay awake",
                    Some(format!("{error:#}")),
                ));
                cx.notify();
            }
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

    /// Apply a validated profile after the board took its feeds.
    pub fn apply_status_profile(
        &mut self,
        old: &StatusConfig,
        wallpapers_changed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.update_feed_panels(cx);
        if wallpapers_changed {
            self.swipe = None;
            self.incoming_panels = None;
            self.reload_wallpapers(window, cx);
        }
        self.show_config_in_picker(old, wallpapers_changed, window, cx);
        self.update_t3_code_button(cx);
        cx.notify();
    }

    /// Draw the notice about the configuration file again. An open picker
    /// covers the dashboard, so it shows the notice too.
    pub fn config_notice_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(picker) = &self.picker {
            let notice = self.carousel.read(cx).config_notice.clone();
            let error = notice.map(|notice| format!("{}. {}", notice.title, notice.detail));
            picker
                .view
                .update(cx, |picker, cx| picker.set_save_error(error, cx));
        }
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
        let modal = self.picker.is_some() || self.update_dialog.is_some();
        let slideshow_taps = !modal && self.carousel.read(cx).playing_playlist().is_some();
        if !slideshow_taps {
            self.swipe = None;
        }
        if modal {
            self.pointer_pressed = false;
            self.swipe_consumed = false;
        }
        self.finish_swipe(window, cx);
        self.update_wallpaper(window, cx);
        self.warm_slideshow(window, cx);
        self.update_slideshow(window, cx);
        self.prepare_incoming_panels(window, cx);
        self.update_listed_failures(cx);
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
        self.update_t3_code_files(window, cx);
        let fullscreen = self.status_is_fullscreen(window);
        if std::mem::replace(&mut self.kept_in_front, fullscreen) != fullscreen {
            self.front_task = keep_window_in_front(fullscreen, window, cx);
        }
        if let Some(picker) = &self.picker {
            picker
                .view
                .update(cx, |picker, _| picker.status_fullscreen = fullscreen);
        }
        let show_window_controls =
            self.preview.is_some() || !modal && !self.automatic_slide_in_motion();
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
            .relative()
            .size_full()
            .bg(theme.background())
            .font_family(STATUS_MONO_FONT_FAMILY)
            .line_height(relative(1.25))
            .text_color(theme.text())
            .child(self.wake_input_layer())
            .child(self.touch_scroll.touch_drag_layer())
            .when(slideshow_taps, |root| {
                root.child(self.slideshow_side_hitbox(layout, false, cx))
                    .child(self.slideshow_side_hitbox(layout, true, cx))
            })
            .child(self.slideshow_pages(window, layout, now, cx))
            .when(!modal, |root| root.child(self.dashboard_drag_surface(cx)))
            .when(toolbar_present, |root| {
                let theme = self.fixed_controls_theme(window, cx);
                root.child(self.toolbar(s, theme, window, show_window_controls, cx))
            })
            .children(
                self.btop
                    .as_ref()
                    .filter(|_| !modal)
                    .map(|btop| btop.view.clone()),
            )
            .children(
                self.t3_code
                    .as_ref()
                    .filter(|t3_code| t3_code.open && !modal)
                    .map(|t3_code| t3_code.view.clone()),
            )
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
            )
            .child(self.touch_scroll.touch_release_layer());
        self.redraw.schedule_status_redraw(cx);
        root
    }
}
