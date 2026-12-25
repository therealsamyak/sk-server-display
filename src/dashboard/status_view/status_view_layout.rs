//! Dashboard layout and interactive overlays.

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Entity, FontWeight, Hsla, IntoElement, MouseButton,
    Role, Stateful, StyleRefinement, Window, div, linear_color_stop, linear_gradient, prelude::*,
    px, relative, rgb,
};
use time::{OffsetDateTime, UtcOffset};

use super::{
    FeedDetailsSession, FeedExpansions, StatusView, WallpaperPreview,
    status_slideshow_swipe::SWIPE_SLOP,
};
use crate::dashboard::status_elements::{centered_row, status_column, status_text};
use crate::{
    dashboard::{
        status_format::{format_status_age, format_status_clock, format_status_date},
        status_panel::{FeedPanelView, expanded_panel_height, side_panel_height},
        status_redraw::StatusRedrawTimer,
        status_theme::{HOST_CARD_HEIGHT, PANEL_GAP, Scale, StatusLayout, StatusTheme},
    },
    metrics::{FeedFreshness, StatusCollector, StatusFeed},
    wallpaper::{PanelGroup, StatusStyle, StyleAnchor, StyleArea, StyleArrangement, WallpaperId},
};

/// Feed views for one wallpaper, with its expanded cards if open.
#[derive(Clone, Copy)]
pub(super) struct PagePanels<'a> {
    pub(super) regular: &'a [Entity<FeedPanelView>],
    pub(super) details: &'a FeedExpansions<FeedDetailsSession>,
    /// Incoming wallpaper of a swipe page. `None` for the active page.
    pub(super) incoming: Option<WallpaperId>,
}

impl PagePanels<'_> {
    fn expanded_panel(&self, index: usize) -> Option<&Entity<FeedPanelView>> {
        let details = self.details.expanded_session(index)?;
        match self.incoming {
            None => Some(&details.panel),
            Some(id) => details
                .incoming
                .as_ref()
                .filter(|(wallpaper, _)| *wallpaper == id)
                .map(|(_, panel)| panel),
        }
    }
}

/// Alert for a feed that is stale or offline. Live feeds give none.
fn feed_alert(
    s: Scale,
    theme: StatusTheme,
    feed: &StatusFeed,
    freshness: FeedFreshness,
    redraw: &StatusRedrawTimer,
) -> Option<Div> {
    let name = || format!("{} ({})", feed.spec.title, feed.spec.source);
    let (color, title, detail) = match freshness {
        FeedFreshness::Stale => (
            theme.warn(),
            format!("{} is not responding.", name()),
            format!(
                "Data is {} old. {}",
                feed.last_success_age()
                    .map(|age| redraw.status_age_text(age))
                    .unwrap_or_default(),
                feed.last_poll_error().unwrap_or_default(),
            ),
        ),
        FeedFreshness::Offline => (
            theme.bad(),
            format!("{} is offline.", name()),
            format!(
                "Retrying every {}.",
                format_status_age(feed.policy.poll_interval)
            ),
        ),
        FeedFreshness::Waiting | FeedFreshness::Live => return None,
    };
    Some(alert_row(s, theme, color, title, detail))
}

/// Alert with a title and detail in the dashboard's current theme.
pub(super) fn alert_row(
    s: Scale,
    theme: StatusTheme,
    color: Hsla,
    title: String,
    detail: String,
) -> Div {
    status_column()
        .occlude()
        .max_w_full()
        .gap(s(2.))
        .px(s(16.))
        .py(s(8.))
        .rounded(s(8.))
        .bg(theme.panel())
        .border_1()
        .border_color(color.opacity(0.7))
        .child(
            div()
                .text_size(s(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color)
                .child(title),
        )
        .child(
            status_text(s(13.), theme.muted())
                .text_ellipsis()
                .line_clamp(2)
                .child(detail),
        )
}

pub(super) const CONTROL_HORIZONTAL_PADDING: f32 = 12.;
pub(super) const CONTROL_TEXT_SIZE: f32 = 13.;
pub(super) const CONTROL_VERTICAL_PADDING: f32 = 4.;

/// Scale and theme used by the top controls and modal actions.
#[derive(Clone, Copy)]
pub(super) struct StatusControls<'a> {
    /// Dashboard control scale.
    pub(super) s: Scale<'a>,
    /// Dashboard control colors.
    pub(super) theme: StatusTheme,
}

impl StatusControls<'_> {
    /// Button with a tap guard for the slideshow gesture.
    pub(super) fn control_button(
        self,
        id: &'static str,
        label: &'static str,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        self.control_button_with_content(id, label, label, on_click)
    }

    /// Control button as wide as the widest of `labels`, so a label change never
    /// shifts the toolbar. Hidden rows of zero height hold the other labels.
    pub(super) fn fixed_width_control_button(
        self,
        id: &'static str,
        label: &'static str,
        labels: &'static [&'static str],
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let content = status_column().items_center().child(label).children(
            labels
                .iter()
                .filter(|other| **other != label)
                .map(|other| div().h_0().overflow_hidden().invisible().child(*other)),
        );
        self.control_button_with_content(id, label, content, on_click)
    }

    fn control_button_with_content(
        self,
        id: &'static str,
        label: &'static str,
        content: impl IntoElement,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        self.toolbar_button(id, label, CONTROL_HORIZONTAL_PADDING)
            .min_h(px(44.))
            .flex()
            .items_center()
            .border_1()
            .border_color(self.theme.panel_border())
            .on_click(move |event, window, cx| {
                cx.stop_propagation();
                if let ClickEvent::Mouse(event) = event {
                    let movement = event.up.position - event.down.position;
                    if movement.x.abs().max(movement.y.abs()) >= SWIPE_SLOP {
                        return;
                    }
                }
                on_click(event, window, cx);
            })
            .child(content)
    }

    /// Shared appearance and pointer capture for top controls.
    pub(super) fn toolbar_button(
        self,
        id: &'static str,
        label: &'static str,
        padding: f32,
    ) -> Stateful<Div> {
        let Self { s, theme } = self;
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label)
            .px(s(padding))
            .py(s(CONTROL_VERTICAL_PADDING))
            .rounded(s(6.))
            .text_size(s(CONTROL_TEXT_SIZE))
            .bg(theme.panel())
            .text_color(theme.muted())
            .cursor_pointer()
            .hover(move |style| style.text_color(theme.text()))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    }
}

impl StatusView {
    fn feed_card(
        &self,
        index: usize,
        feed: &StatusFeed,
        panels: PagePanels<'_>,
        band: bool,
        layout: StatusLayout,
        cx: &Context<Self>,
    ) -> AnyElement {
        let expandable = feed.spec.collector.has_expandable_panel();
        let panel = &panels.regular[index];
        if band && !expandable {
            let style = StyleRefinement::default().min_w_0();
            let style = if matches!(feed.spec.collector, StatusCollector::TailnetHost(_)) {
                style.flex_none().h(layout.scale(HOST_CARD_HEIGHT))
            } else {
                style.flex_1().min_h_0()
            };
            return panel.clone().cached(style).into_any_element();
        }
        let detail = panels.expanded_panel(index).filter(|_| expandable);
        let height = if detail.is_some() {
            expanded_panel_height(feed, layout)
        } else {
            side_panel_height(feed, &self.carded)
        };
        let card = div().occlude().w_full().h(layout.scale(height)).flex_none();
        let panel = detail
            .unwrap_or(panel)
            .clone()
            .cached(StyleRefinement::default().size_full());
        if !expandable {
            return card.child(panel).into_any_element();
        }
        card.id(("feed-card", index))
            .when(detail.is_none(), |card| {
                card.role(Role::Button)
                    .aria_label(format!("Expand {}", feed.spec.title))
                    .cursor_pointer()
                    .on_click(cx.listener(move |view, _, window, cx| {
                        if !view.swipe_consumed && !view.swipe_in_motion() {
                            view.open_feed_details(index, window, cx)
                        }
                    }))
            })
            .child(panel)
            .into_any_element()
    }

    pub(super) fn wallpaper_preview_bar(
        &self,
        s: Scale,
        theme: StatusTheme,
        preview: &WallpaperPreview,
        cx: &Context<Self>,
    ) -> AnyElement {
        let controls = StatusControls { s, theme };
        let ready = self.preview_ready(preview);
        let message = self.preview_error.clone().unwrap_or_else(|| {
            if ready {
                preview.title.clone()
            } else {
                "Loading preview…".into()
            }
        });
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .items_end()
            .pb(s(10.))
            .child(
                centered_row()
                    .gap(s(12.))
                    .max_w_full()
                    .flex_wrap()
                    .p(s(8.))
                    .rounded(s(8.))
                    .bg(rgb(0x1e2630))
                    .text_color(rgb(0xf3f5f7))
                    .child(
                        div()
                            .px(s(6.))
                            .text_size(s(14.))
                            .max_w(s(520.))
                            .child(message),
                    )
                    .child(controls.control_button(
                        "cancel-wallpaper-preview",
                        "Back",
                        cx.listener(|view, _, window, cx| view.cancel_preview(window, cx)),
                    ))
                    .when(ready, |bar| {
                        bar.child(controls.control_button(
                            "apply-wallpaper-preview",
                            "Use wallpaper",
                            cx.listener(|view, _, window, cx| view.apply_preview(window, cx)),
                        ))
                    }),
            )
            .into_any_element()
    }

    /// Render the clock and live feed cards in the wallpaper's layout.
    pub(super) fn dashboard_content(
        &self,
        layout: StatusLayout,
        now: OffsetDateTime,
        style: StatusStyle,
        panels: PagePanels<'_>,
        cx: &Context<Self>,
    ) -> Div {
        let scale = move |value| layout.scale(value);
        let s: Scale = &scale;
        let theme = StatusTheme(style.palette);
        let warn = |title: &str, detail: &str| {
            alert_row(s, theme, theme.warn(), title.into(), detail.into()).into_any_element()
        };
        let mut alerts: Vec<_> = [
            self.refresh_failed.then(|| {
                warn(
                    "Could not reload configuration",
                    "Check the configuration file, then select Refresh again.",
                )
            }),
            (self.preview.is_none() && self.carousel.read(cx).playback_art_unavailable()).then(
                || {
                    warn(
                        "Wallpaper unavailable",
                        "Open Wallpaper to check the image or choose another.",
                    )
                },
            ),
        ]
        .into_iter()
        .flatten()
        .collect();
        let board = self.board.read(cx);
        for feed in board.status_feeds() {
            if let Some(change) = board.next_freshness_change(feed) {
                self.redraw.redraw_after(change);
            }
            if let Some(alert) =
                feed_alert(s, theme, feed, board.feed_freshness(feed), &self.redraw)
            {
                alerts.push(alert.into_any_element());
            }
        }

        let clock = status_clock(
            s,
            style,
            now,
            UtcOffset::from_whole_seconds(chrono::Local::now().offset().local_minus_utc())
                .unwrap_or(UtcOffset::UTC),
        );
        let notices = status_column().w_full().gap(s(8.)).children(alerts);
        match style.arrangement {
            StyleArrangement::Band => {
                self.band_content(s, layout, clock, notices.w(relative(0.5)), panels, cx)
            }
            StyleArrangement::Sides { left, right } => div()
                .size_full()
                .relative()
                .children(
                    [(left, false), (right, true)]
                        .into_iter()
                        .filter(|(area, _)| area.width > 0.)
                        .map(|(area, is_right)| area_shade(s, theme, layout, area, is_right)),
                )
                .child(self.sides_content(
                    s,
                    layout,
                    clock.child(notices),
                    [left, right],
                    panels,
                    cx,
                )),
        }
    }

    /// Band arrangement: the clock and the notices at the top, all panels in
    /// a band at the bottom.
    fn band_content(
        &self,
        s: Scale,
        layout: StatusLayout,
        clock: Div,
        notices: Div,
        panels: PagePanels<'_>,
        cx: &Context<Self>,
    ) -> Div {
        let board = self.board.read(cx);
        let top = div()
            .flex_1()
            .min_h_0()
            .flex()
            .justify_between()
            .items_start()
            .gap(s(32.))
            .child(clock)
            .child(notices.items_end());
        let mut host_panels = Vec::new();
        let mut service_panels = Vec::new();
        let mut side_panels = Vec::new();
        for (index, feed) in board
            .status_feeds()
            .iter()
            .take(panels.regular.len())
            .enumerate()
        {
            let panel = self.feed_card(index, feed, panels, true, layout, cx);
            match &feed.spec.collector {
                StatusCollector::Glances(_)
                | StatusCollector::Local(_)
                | StatusCollector::TailnetHost(_) => host_panels.push(panel),
                StatusCollector::Kuma(_) => service_panels.push(panel),
                StatusCollector::Scrutiny(_) | StatusCollector::Tailscale(_) => {
                    side_panels.push(panel)
                }
            }
        }
        let host_count = host_panels.len();
        let column = |panels: Vec<AnyElement>, grow: f32| {
            (!panels.is_empty()).then(|| panel_column(grow).gap(s(PANEL_GAP)).children(panels))
        };
        let host_columns = if host_count <= 2 {
            let grow = if host_count == 1 { 1.3 } else { 1. };
            host_panels
                .into_iter()
                .filter_map(|panel| column(vec![panel], grow))
                .collect()
        } else {
            column(host_panels, 1.3).into_iter().collect::<Vec<_>>()
        };
        let panels = div()
            .h(s(layout.panel_area))
            .flex()
            .gap(s(PANEL_GAP))
            .children(host_columns)
            .children(column(service_panels, 1.))
            .children(column(side_panels, 1.));
        status_column()
            .relative()
            .size_full()
            .gap(s(24.))
            .p(s(SCREEN_PADDING))
            .child(top)
            .child(panels)
    }

    /// Side arrangement: one column area at each edge, the middle free for
    /// the art. `clock` holds the clock and the notices.
    fn sides_content(
        &self,
        s: Scale,
        layout: StatusLayout,
        clock: Div,
        [left, right]: [StyleArea; 2],
        panels: PagePanels<'_>,
        cx: &Context<Self>,
    ) -> Div {
        let board = self.board.read(cx);
        let mut hosts = Vec::new();
        let mut others = Vec::new();
        for (index, feed) in board
            .status_feeds()
            .iter()
            .take(panels.regular.len())
            .enumerate()
        {
            let panel = self.feed_card(index, feed, panels, false, layout, cx);
            if feed.spec.collector.is_host_collector() {
                hosts.push(panel);
            } else {
                others.push(panel);
            }
        }
        let mut clock = Some(clock);
        let mut area = |area: StyleArea, is_right: bool| {
            (area.width > 0.).then(|| {
                let area_clock = area
                    .clock
                    .and_then(|anchor| clock.take().map(|c| (anchor, c)));
                let mut columns: Vec<SideColumn> = area
                    .groups
                    .iter()
                    .map(|group| match group {
                        PanelGroup::Hosts => (None, std::mem::take(&mut hosts), 1.),
                        PanelGroup::Others => {
                            (None, std::mem::take(&mut others), OTHERS_COLUMN_GROW)
                        }
                    })
                    .collect();
                // The clock stands on the host column, or alone.
                let clock_column = area
                    .groups
                    .iter()
                    .position(|group| *group == PanelGroup::Hosts)
                    .unwrap_or(0);
                match columns.get_mut(clock_column) {
                    Some(column) => column.0 = area_clock,
                    None => columns.push((area_clock, Vec::new(), 1.)),
                }
                if is_right {
                    columns.reverse();
                }
                div()
                    .flex_none()
                    .w(s(side_area_width(layout, area)))
                    .h_full()
                    .flex()
                    .gap(s(PANEL_GAP))
                    .children(columns.into_iter().map(|(clock, panels, grow)| {
                        side_column(s, clock, panels, area.panels, grow)
                    }))
            })
        };
        // The left area takes its groups first. The right area gets the rest.
        let left_area = area(left, false);
        let right_area = area(right, true);
        div()
            .relative()
            .size_full()
            .flex()
            .gap(s(PANEL_GAP))
            .p(s(SCREEN_PADDING))
            .children(left_area)
            .child(div().flex_1())
            .children(right_area)
    }
}

/// One column of a side area: the clock block with its anchor, if any, and
/// the panels.
type SideColumn = (Option<(StyleAnchor, Div)>, Vec<AnyElement>, f32);

/// Width share of the services, disks, and tailnet column next to a host
/// column. Its rows have more columns than the host cards.
const OTHERS_COLUMN_GROW: f32 = 1.15;

/// Padding at the window edges, in design pixels.
pub(super) const SCREEN_PADDING: f32 = 32.;

/// Width of a wallpaper's side columns, in design pixels.
pub(super) fn side_area_width(layout: StatusLayout, area: StyleArea) -> f32 {
    area.width * (layout.width - 2. * SCREEN_PADDING)
}

/// Width of the shade fade beyond a side area, in design pixels.
const SHADE_FADE: f32 = 200.;

fn panel_column(grow: f32) -> Div {
    status_column()
        .min_w_0()
        .h_full()
        .flex_grow(grow)
        .flex_basis(relative(0.))
}

/// One column of a side area: the clock block, if any, and a panel stack.
fn side_column(
    s: Scale,
    clock: Option<(StyleAnchor, Div)>,
    panels: Vec<AnyElement>,
    anchor: StyleAnchor,
    grow: f32,
) -> Div {
    let stack = (!panels.is_empty()).then(|| {
        status_column()
            .w_full()
            .min_h_0()
            .flex_shrink(1.)
            .gap(s(PANEL_GAP))
            .children(panels)
    });
    let column = panel_column(grow).gap(s(24.));
    match (clock, stack) {
        (Some((clock_anchor, clock)), Some(stack)) => {
            let clock = clock.flex_none();
            // A free space between the two blocks puts each at its own edge.
            let spacer = (clock_anchor != anchor).then(|| div().flex_1());
            let column = column.when(
                clock_anchor == StyleAnchor::Bottom && anchor == StyleAnchor::Bottom,
                |column| column.justify_end(),
            );
            match clock_anchor {
                StyleAnchor::Top => column.child(clock).children(spacer).child(stack),
                StyleAnchor::Bottom => column.child(stack).children(spacer).child(clock),
            }
        }
        (Some((clock_anchor, clock)), None) => column
            .when(clock_anchor == StyleAnchor::Bottom, |column| {
                column.justify_end()
            })
            .child(clock),
        (None, Some(stack)) => column
            .when(anchor == StyleAnchor::Bottom, |column| column.justify_end())
            .child(stack),
        (None, None) => column,
    }
}

/// Shade behind one side area. It fades out toward the middle of the screen.
fn area_shade(
    s: Scale,
    theme: StatusTheme,
    layout: StatusLayout,
    area: StyleArea,
    is_right: bool,
) -> Div {
    let solid = SCREEN_PADDING + side_area_width(layout, area);
    let total = solid + SHADE_FADE;
    let shade = theme.shade();
    let gradient = linear_gradient(
        if is_right { 270. } else { 90. },
        linear_color_stop(shade, solid / total),
        linear_color_stop(shade.opacity(0.), 1.),
    );
    let strip = div().absolute().top_0().bottom_0().w(s(total)).bg(gradient);
    if is_right {
        strip.right_0()
    } else {
        strip.left_0()
    }
}

/// Clock and date for the selected wallpaper.
fn status_clock(s: Scale, style: StatusStyle, now: OffsetDateTime, offset: UtcOffset) -> Div {
    let kind = style.kind;
    let theme = StatusTheme(style.palette);
    status_column().min_w_0().gap(s(16.)).child(
        status_column()
            .occlude()
            .font_family(kind.clock_family)
            .child(
                div()
                    .text_size(s(kind.clock_size))
                    .line_height(relative(1.))
                    .whitespace_nowrap()
                    .when(kind.clock_light, |clock| {
                        clock.font_weight(FontWeight::LIGHT)
                    })
                    .text_color(theme.clock())
                    .child(format_status_clock(now, offset)),
            )
            .child(
                div()
                    .px(s(4.))
                    .text_size(s(28.))
                    .text_color(theme.date())
                    .child(format_status_date(now, offset)),
            ),
    )
}
