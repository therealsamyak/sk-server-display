//! Dashboard layout and interactive overlays.

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Div, Entity, FontWeight, Hsla, IntoElement,
    MouseButton, Pixels, Role, ScrollHandle, Stateful, StyleRefinement, Window, canvas, div, fill,
    point, prelude::*, px, relative, rgb, size,
};
use time::OffsetDateTime;

use super::{
    FeedDetailsSession, FeedExpansions, StatusView, WallpaperPreview,
    slideshow_swipe::{StackScrolls, mouse_click_exceeded_slop, stack_overflows},
};
use crate::dashboard::elements::{centered_row, status_column, status_text};
use crate::{
    dashboard::{
        format::{DisplayFormats, format_status_age, format_status_clock, format_status_date},
        panel::{FeedPanelView, MIN_EXPANDED_HEIGHT, expanded_panel_height, side_panel_height},
        redraw::StatusRedrawTimer,
        theme::{HOST_CARD_HEIGHT, PANEL_GAP, Scale, StatusLayout, StatusTheme},
    },
    metrics::{ClockFormat, FeedData, FeedFreshness, StatusCollector, StatusFeed},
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
                format_status_age(feed.spec.poll_interval)
            ),
        ),
        FeedFreshness::Waiting | FeedFreshness::Live => return None,
    };
    Some(alert_row(s, theme, color, title, detail))
}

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

pub(super) const TOOLBAR_CONTROL_GAP: f32 = 8.;

pub(super) fn control_button_height(s: Scale) -> Pixels {
    px(44.).max(s(1.25 * CONTROL_TEXT_SIZE + 2. * CONTROL_VERTICAL_PADDING) + px(2.))
}

/// Scale and theme used by the top controls and modal actions.
#[derive(Clone, Copy)]
pub(super) struct StatusControls<'a> {
    pub(super) s: Scale<'a>,
    pub(super) theme: StatusTheme,
    /// Same width for each button. Without it, a button fits its label.
    pub(super) button_width: Option<Pixels>,
}

impl StatusControls<'_> {
    /// Button with a tap guard for the slideshow gesture.
    pub(super) fn control_button(
        self,
        id: &'static str,
        label: &'static str,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        self.toolbar_button(id, label, CONTROL_HORIZONTAL_PADDING)
            .when_some(self.button_width, |button, width| button.w(width))
            .min_h(px(44.))
            .flex()
            .items_center()
            .justify_center()
            .border_1()
            .border_color(self.theme.panel_border())
            .on_click(move |event, window, cx| {
                cx.stop_propagation();
                if mouse_click_exceeded_slop(event) {
                    return;
                }
                on_click(event, window, cx);
            })
            .child(label)
    }

    /// Shared appearance and pointer capture for top controls.
    pub(super) fn toolbar_button(
        self,
        id: &'static str,
        label: &'static str,
        padding: f32,
    ) -> Stateful<Div> {
        let theme = self.theme;
        self.toolbar_label(id, padding)
            .role(Role::Button)
            .aria_label(label)
            .cursor_pointer()
            .hover(move |style| style.text_color(theme.text()))
    }

    /// Text with the look of a button at rest. A press on it does nothing.
    pub(super) fn toolbar_label(self, id: &'static str, padding: f32) -> Stateful<Div> {
        let Self { s, theme, .. } = self;
        div()
            .id(id)
            .px(s(padding))
            .py(s(CONTROL_VERTICAL_PADDING))
            .rounded(s(6.))
            .text_size(s(CONTROL_TEXT_SIZE))
            .bg(theme.panel())
            .text_color(theme.muted())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    }
}

impl StatusView {
    /// Space for Settings, T3 Code and a shown System update button above
    /// the content at the top right.
    fn permanent_controls_space(&self, s: Scale, cx: &App) -> Pixels {
        let buttons = if self.system_update_waits(cx) { 3. } else { 2. };
        (control_button_height(s) + s(TOOLBAR_CONTROL_GAP)) * buttons
    }

    /// A computer without agent sessions or a usage proxy shows no usage card
    /// until the user opens it.
    fn hides_empty_usage(&self, index: usize, feed: &StatusFeed) -> bool {
        matches!(feed.spec.collector, StatusCollector::Usage(_))
            && self.details.expanded_session(index).is_none()
            && !matches!(feed.latest_reading(), Some(FeedData::Usage(usage)) if !usage.is_empty())
    }

    /// Whether the collapsed card of a feed shows its failing services.
    fn lists_failures(&self, index: usize, feed: &StatusFeed) -> bool {
        feed.spec
            .collector
            .feed_expansion_group()
            .is_some_and(|group| self.details.leaves_room_for_failures(index, group))
    }

    /// Give each panel the same answer that sets the height of its card.
    pub(super) fn update_listed_failures(&self, cx: &mut Context<Self>) {
        let lists_failures: Vec<_> = self
            .board
            .read(cx)
            .status_feeds()
            .iter()
            .enumerate()
            .map(|(index, feed)| self.lists_failures(index, feed))
            .collect();
        let incoming = self.incoming_panels.iter().map(|page| &page.panels);
        for panels in std::iter::once(&self.panels).chain(incoming) {
            for (panel, &lists_failures) in panels.iter().zip(&lists_failures) {
                panel.update(cx, |panel, cx| panel.set_lists_failures(lists_failures, cx));
            }
        }
    }

    fn feed_card(
        &self,
        index: usize,
        feed: &StatusFeed,
        panels: PagePanels<'_>,
        band: bool,
        layout: StatusLayout,
        cx: &Context<Self>,
    ) -> AnyElement {
        let expandable = feed.spec.collector.feed_expansion_group().is_some();
        let panel = &panels.regular[index];
        let collapsed_height = || {
            let (freshness, _) = self.board.read(cx).feed_freshness(feed);
            side_panel_height(
                feed,
                freshness,
                self.lists_failures(index, feed),
                &self.carded,
            )
        };
        if band && !expandable {
            let style = StyleRefinement::default().min_w_0();
            let style = if matches!(feed.spec.collector, StatusCollector::TailnetHost(_)) {
                style.flex_none().h(layout.scale(HOST_CARD_HEIGHT))
            } else {
                style.flex_1().min_h(layout.scale(collapsed_height()))
            };
            return panel.clone().cached(style).into_any_element();
        }
        let detail = panels.expanded_panel(index).filter(|_| expandable);
        let height = if detail.is_some() {
            expanded_panel_height(feed, layout)
        } else {
            collapsed_height()
        };
        let card = div()
            .block_mouse_except_scroll()
            .w_full()
            .h(layout.scale(height))
            .flex_none()
            // An expanded card scrolls, so it can leave room for the other cards.
            .when_some(detail.cloned(), |card, detail| {
                card.flex_shrink(1.)
                    .min_h(layout.scale(height.min(MIN_EXPANDED_HEIGHT)))
                    // The card stack scrolls only after the content of the card.
                    .on_scroll(move |_, _, cx| {
                        if detail.read(cx).detail_scrolls_further() {
                            cx.stop_propagation();
                        }
                    })
            });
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
        let controls = StatusControls {
            s,
            theme,
            button_width: None,
        };
        let ready = preview.loaded;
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
                        "Open Settings to check the image or choose another.",
                    )
                },
            ),
        ]
        .into_iter()
        .flatten()
        .collect();
        let board = self.board.read(cx);
        for feed in board.status_feeds() {
            let (freshness, next_change) = board.feed_freshness(feed);
            if let Some(change) = next_change {
                self.redraw.redraw_after(change);
            }
            if let Some(alert) = feed_alert(s, theme, feed, freshness, &self.redraw) {
                alerts.push(alert.into_any_element());
            }
        }

        let clock = status_clock(s, style, now, cx.global::<DisplayFormats>().clock);
        let notices = status_column().w_full().gap(s(8.)).children(alerts);
        let page = panels.incoming.unwrap_or(self.wallpaper.shown);
        let stacks = PageStacks {
            s,
            scrolls: self.card_stacks.page_scrolls(page),
            reveal: self.card_stacks.reveal.take(),
            mark: theme.clock().opacity(0.35),
        };
        let arrangement = style.arrangement;
        #[cfg(debug_assertions)]
        let arrangement = qa_corner_arrangement().unwrap_or(arrangement);
        match arrangement {
            StyleArrangement::Band => {
                self.band_content(stacks, layout, clock, notices.w(relative(0.5)), panels, cx)
            }
            StyleArrangement::Sides { left, right } => self.sides_content(
                stacks,
                layout,
                clock.child(notices),
                [left, right],
                panels,
                cx,
            ),
        }
    }

    /// Band arrangement: the clock and the notices at the top, all panels in
    /// a band at the bottom.
    fn band_content(
        &self,
        stacks: PageStacks<'_>,
        layout: StatusLayout,
        clock: Div,
        notices: Div,
        panels: PagePanels<'_>,
        cx: &Context<Self>,
    ) -> Div {
        let s = stacks.s;
        let board = self.board.read(cx);
        let top = div()
            .flex_1()
            .min_h_0()
            .flex()
            .justify_between()
            .items_start()
            .gap(s(32.))
            .child(clock)
            .child(notices.items_end().pt(self.permanent_controls_space(s, cx)));
        let mut host_panels = Vec::new();
        let mut service_panels = Vec::new();
        let mut side_panels = Vec::new();
        for (index, feed) in board
            .status_feeds()
            .iter()
            .take(panels.regular.len())
            .enumerate()
        {
            if self.hides_empty_usage(index, feed) {
                continue;
            }
            let panel = (index, self.feed_card(index, feed, panels, true, layout, cx));
            match &feed.spec.collector {
                StatusCollector::Glances(_)
                | StatusCollector::Local(_)
                | StatusCollector::TailnetHost(_) => host_panels.push(panel),
                StatusCollector::Kuma(_) | StatusCollector::Usage(_) => service_panels.push(panel),
                StatusCollector::Scrutiny(_) | StatusCollector::Tailscale(_) => {
                    side_panels.push(panel)
                }
            }
        }
        let mut stack_index = 0..;
        let mut column = |panels: Vec<StackCard>, grow: f32| {
            let index = stack_index.next()?;
            (!panels.is_empty()).then(|| stacks.card_stack(panel_column(grow), index, panels))
        };
        let host_columns = if host_panels.len() == 2 {
            host_panels
                .into_iter()
                .filter_map(|panel| column(vec![panel], 1.))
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
        stacks: PageStacks<'_>,
        layout: StatusLayout,
        clock: Div,
        [left, right]: [StyleArea; 2],
        panels: PagePanels<'_>,
        cx: &Context<Self>,
    ) -> Div {
        let s = stacks.s;
        let board = self.board.read(cx);
        let mut hosts = Vec::new();
        let mut others = Vec::new();
        for (index, feed) in board
            .status_feeds()
            .iter()
            .take(panels.regular.len())
            .enumerate()
        {
            if self.hides_empty_usage(index, feed) {
                continue;
            }
            let panel = (
                index,
                self.feed_card(index, feed, panels, false, layout, cx),
            );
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
                        PanelGroup::Hosts => (None, (0, std::mem::take(&mut hosts)), 1.),
                        PanelGroup::Others => {
                            (None, (1, std::mem::take(&mut others)), OTHERS_COLUMN_GROW)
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
                    None => columns.push((area_clock, (0, Vec::new()), 1.)),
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
                        side_column(&stacks, clock, panels, area.panels, grow)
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
            .children(right_area.map(|area| area.pt(self.permanent_controls_space(s, cx))))
    }
}

/// Let desktop QA exercise corner combinations without changing wallpaper presets.
#[cfg(debug_assertions)]
fn qa_corner_arrangement() -> Option<StyleArrangement> {
    let corners = std::env::var("STATUS_DISPLAY_QA_CORNERS").ok()?;
    let [usage, hosts, clock]: [u8; 3] = corners.as_bytes().try_into().ok()?;
    let corner = |value| match value {
        b'0' => Some((false, StyleAnchor::Top)),
        b'1' => Some((true, StyleAnchor::Top)),
        b'2' => Some((false, StyleAnchor::Bottom)),
        b'3' => Some((true, StyleAnchor::Bottom)),
        _ => None,
    };
    let (usage_right, usage_anchor) = corner(usage)?;
    let (hosts_right, hosts_anchor) = corner(hosts)?;
    let (clock_right, clock_anchor) = corner(clock)?;
    if usage_right == hosts_right || usage == clock || hosts == clock {
        return None;
    }
    let area = |right| StyleArea {
        width: 0.30,
        clock: (clock_right == right).then_some(clock_anchor),
        groups: if usage_right == right {
            &[PanelGroup::Others]
        } else {
            &[PanelGroup::Hosts]
        },
        panels: if usage_right == right {
            usage_anchor
        } else {
            hosts_anchor
        },
    };
    Some(StyleArrangement::Sides {
        left: area(false),
        right: area(true),
    })
}

/// A feed index and its card.
type StackCard = (usize, AnyElement);

/// What the card stacks of one page share.
struct PageStacks<'a> {
    s: Scale<'a>,
    scrolls: StackScrolls,
    reveal: Option<usize>,
    /// Color of the mark beside a stack with hidden cards.
    mark: Hsla,
}

impl PageStacks<'_> {
    /// Put cards in `column`. They scroll when they are higher than the column.
    fn card_stack(&self, column: Div, index: usize, cards: Vec<StackCard>) -> Div {
        let scroll = &self.scrolls[index];
        if let Some(card) = cards
            .iter()
            .position(|(feed, _)| Some(*feed) == self.reveal)
        {
            scroll.scroll_to_item(card);
        }
        column
            .child(
                status_column()
                    .id(("card-stack", index))
                    .w_full()
                    .min_h_0()
                    .flex_grow(1.)
                    .flex_shrink(1.)
                    .gap((self.s)(PANEL_GAP))
                    .overflow_y_scroll()
                    .track_scroll(scroll)
                    .children(cards.into_iter().map(|(_, card)| card)),
            )
            .child(scroll_mark(self.s, scroll.clone(), self.mark))
    }
}

/// Thin bar in the gap beside a stack with hidden cards, at the scroll position.
/// It paints after the stack, so it reads the stack size of the same frame.
fn scroll_mark(s: Scale, scroll: ScrollHandle, color: Hsla) -> impl IntoElement {
    let (gap, width, min_height) = (s(5.), s(3.), s(24.));
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            if !stack_overflows(&scroll) {
                return;
            }
            let stack = scroll.bounds();
            let hidden = scroll.max_offset().y;
            let visible = stack.size.height;
            let height = (visible * (visible / (visible + hidden))).max(min_height);
            let top = (visible - height) * (-scroll.offset().y / hidden);
            let bar = Bounds::new(
                point(stack.right() + gap, stack.top() + top),
                size(width, height),
            );
            window.paint_quad(fill(bar, color).corner_radii(width / 2.));
        },
    )
    .absolute()
}

/// The clock, the stack index with its cards, and the width share.
type SideColumn = (Option<(StyleAnchor, Div)>, (usize, Vec<StackCard>), f32);

/// Width share of the services, disks, and tailnet column next to a host
/// column. Its rows have more columns than the host cards.
const OTHERS_COLUMN_GROW: f32 = 1.15;

/// Padding at the window edges, in design pixels.
pub(super) const SCREEN_PADDING: f32 = 32.;

/// Width of a wallpaper's side columns, in design pixels.
pub(super) fn side_area_width(layout: StatusLayout, area: StyleArea) -> f32 {
    area.width * (layout.width - 2. * SCREEN_PADDING)
}

fn panel_column(grow: f32) -> Div {
    status_column()
        .min_w_0()
        .h_full()
        .flex_grow(grow)
        .flex_basis(relative(0.))
}

/// One column of a side area: the clock block, if any, and a panel stack.
fn side_column(
    stacks: &PageStacks<'_>,
    clock: Option<(StyleAnchor, Div)>,
    (index, panels): (usize, Vec<StackCard>),
    anchor: StyleAnchor,
    grow: f32,
) -> Div {
    let stack = (!panels.is_empty()).then(|| {
        let stack = status_column().w_full().min_h_0().flex_shrink(1.);
        stacks.card_stack(stack, index, panels)
    });
    let column = panel_column(grow).gap((stacks.s)(24.));
    match (clock, stack) {
        (Some((clock_anchor, clock)), Some(stack)) => {
            let clock = clock.flex_none();
            // A free space between the two blocks puts each at its own edge.
            let spacer = div().flex_1();
            match clock_anchor {
                StyleAnchor::Top => column.child(clock).child(spacer).child(stack),
                StyleAnchor::Bottom => column.child(stack).child(spacer).child(clock),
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

/// Text with a thin contrasting edge around its letters, for text directly on a wallpaper.
/// The art beside the letters keeps its own colors.
fn edged_text(s: Scale, color: Hsla, edge_opacity: f32, text: String) -> Div {
    const EDGE: f32 = 1.6;
    let edge = if color.l > 0.5 {
        gpui::black()
    } else {
        gpui::white()
    }
    .opacity(edge_opacity);
    let offsets = [-EDGE, 0., EDGE]
        .into_iter()
        .flat_map(|x| [-EDGE, 0., EDGE].map(|y| (x, y)))
        .filter(|offset| *offset != (0., 0.));
    let text = gpui::SharedString::from(text);
    div()
        .relative()
        .children(offsets.map(|(x, y)| {
            div()
                .absolute()
                .left(s(x))
                .top(s(y))
                .text_color(edge)
                .child(text.clone())
        }))
        .child(div().relative().text_color(color).child(text.clone()))
}

fn status_clock(s: Scale, style: StatusStyle, now: OffsetDateTime, format: ClockFormat) -> Div {
    let offset = now.offset();
    let kind = style.kind;
    let theme = StatusTheme(style.palette);
    // A smaller 12-hour clock leaves room for AM or PM in the narrowest column.
    let clock_size = match format {
        ClockFormat::Hours24 => kind.clock_size,
        ClockFormat::Hours12 => kind.clock_size * 0.88,
    };
    let period_size = clock_size * 0.22;
    // The bundled Plex fonts have their baseline this far above the line box bottom.
    const BASELINE: f32 = 0.125;
    let text = format_status_clock(now, offset, format);
    let (time, period) = match text.split_once(' ') {
        Some((time, period)) => (time, Some(period)),
        None => (text.as_str(), None),
    };
    status_column().min_w_0().gap(s(16.)).child(
        status_column()
            .occlude()
            .font_family(kind.clock_family)
            .child(
                div()
                    .flex()
                    .items_end()
                    .text_size(s(clock_size))
                    .line_height(relative(1.))
                    .whitespace_nowrap()
                    .child(edged_text(s, theme.clock(), 0.28, time.into()))
                    .children(period.map(|period| {
                        div()
                            .pl(s(clock_size * 0.06))
                            .pb(s((clock_size - period_size) * BASELINE))
                            .text_size(s(period_size))
                            .child(edged_text(s, theme.clock(), 0.28, period.into()))
                    })),
            )
            .child(
                div()
                    .px(s(4.))
                    .text_size(s(28.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .whitespace_nowrap()
                    .child(edged_text(
                        s,
                        theme.date(),
                        0.5,
                        format_status_date(now, offset),
                    )),
            ),
    )
}
