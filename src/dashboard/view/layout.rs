//! The clock, the alerts and the feed cards of one page.

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Entity, FontWeight, Hsla, IntoElement, MouseButton,
    Pixels, ScrollHandle, Stateful, StyleRefinement, Window, canvas, div, fill, prelude::*, px,
    relative,
};
use time::OffsetDateTime;

use super::{StatusView, gesture::click_was_drag, pages::Page};
use crate::{
    config::ClockFormat,
    dashboard::{
        elements::{dashboard_scroll_bar, status_column, status_text},
        format::{DisplayFormats, format_status_age, format_status_clock, format_status_date},
        panel::{FeedPanelView, MIN_EXPANDED_HEIGHT, expanded_panel_height, side_panel_height},
        redraw::StatusRedrawTimer,
        theme::{HOST_CARD_HEIGHT, PANEL_GAP, Scale, StatusLayout, StatusTheme},
    },
    metrics::{FeedFreshness, FeedId, StatusCollector, StatusFeed},
    wallpaper::{PanelGroup, StatusStyle, StyleAnchor, StyleArea, StyleArrangement},
};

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
                    .map_or_else(String::new, |age| redraw.status_age_text(age)),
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

fn alert_row(s: Scale, theme: StatusTheme, color: Hsla, title: String, detail: String) -> Div {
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
    pub(super) fn control_button(
        self,
        id: &'static str,
        label: &'static str,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let theme = self.theme;
        self.toolbar_label(id, CONTROL_HORIZONTAL_PADDING)
            .cursor_pointer()
            .hover(move |style| style.text_color(theme.text()))
            .when_some(self.button_width, Styled::w)
            .min_h(px(44.))
            .flex()
            .items_center()
            .justify_center()
            .border_1()
            .border_color(theme.panel_border())
            .on_click(move |event, window, cx| {
                if !click_was_drag(event) {
                    on_click(event, window, cx);
                }
            })
            .child(label)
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

/// What the cards of one page share.
struct PageCards<'a> {
    page: &'a Page,
    layout: StatusLayout,
    s: Scale<'a>,
    reveal: Option<FeedId>,
}

impl StatusView {
    /// Space for the T3 Code and Settings row, and a shown System update button,
    /// above the content at the top right.
    fn permanent_controls_space(&self, s: Scale, cx: &App) -> Pixels {
        let rows = if self.system_update_waits(cx) { 2. } else { 1. };
        (control_button_height(s) + s(TOOLBAR_CONTROL_GAP)) * rows
    }

    /// The feeds of the page that show, each with its card.
    fn feed_cards<'a>(
        &'a self,
        page: &PageCards<'_>,
        band: bool,
        cx: &'a Context<Self>,
    ) -> Vec<(&'a StatusFeed, AnyElement)> {
        let feeds = self.parts.board.read(cx).status_feeds().iter();
        feeds
            .zip(&page.page.panels)
            .filter(|(feed, _)| !self.hides_empty_usage(feed))
            .map(|(feed, panel)| {
                let collector = &feed.spec.collector;
                if !band || collector.feed_expansion_group().is_some() {
                    return (feed, self.stacked_card(page, feed, panel, cx));
                }
                let style = StyleRefinement::default().min_w_0();
                let style = if matches!(collector, StatusCollector::TailnetHost(_)) {
                    style.flex_none().h((page.s)(HOST_CARD_HEIGHT))
                } else {
                    style.flex_1().min_h((page.s)(self.card_height(feed, cx)))
                };
                (feed, panel.clone().cached(style).into_any_element())
            })
            .collect()
    }

    fn card_height(&self, feed: &StatusFeed, cx: &App) -> f32 {
        let board = self.parts.board.read(cx);
        let (freshness, _) = board.feed_freshness(feed);
        side_panel_height(
            board.status_feeds(),
            feed,
            freshness,
            self.lists_failures(feed),
        )
    }

    /// A card with its own height. A click expands it, if it has more to show.
    fn stacked_card(
        &self,
        page: &PageCards<'_>,
        feed: &StatusFeed,
        panel: &Entity<FeedPanelView>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = feed.id;
        let card = div()
            .id(("feed-card", id.0))
            .block_mouse_except_scroll()
            .w_full();
        let fill = StyleRefinement::default().size_full();
        let Some(detail) = page.page.expanded_panel(id) else {
            return card
                .h((page.s)(self.card_height(feed, cx)))
                .flex_none()
                .when(
                    feed.spec.collector.feed_expansion_group().is_some(),
                    |card| {
                        card.cursor_pointer()
                            .on_click(cx.listener(move |view, _, window, cx| {
                                if !view.gesture.is_sliding() {
                                    view.expand_card(id, window, cx);
                                }
                            }))
                    },
                )
                .child(panel.clone().cached(fill))
                .into_any_element();
        };
        let height = expanded_panel_height(feed, page.layout);
        let scrolled = detail.clone();
        // An expanded card scrolls, so it can leave room for the other cards.
        card.h((page.s)(height))
            .flex_grow(0.)
            .flex_shrink(1.)
            .min_h((page.s)(height.min(MIN_EXPANDED_HEIGHT)))
            // The card stack scrolls only after the content of the card.
            .on_scroll(move |_, _, cx| {
                if scrolled.read(cx).detail_scrolls_further() {
                    cx.stop_propagation();
                }
            })
            .child(detail.clone().cached(fill))
            .into_any_element()
    }

    fn alerts(&self, s: Scale, theme: StatusTheme, cx: &Context<Self>) -> Vec<Div> {
        let warn = |title: &str, detail: &str| {
            alert_row(s, theme, theme.warn(), title.into(), detail.into())
        };
        let carousel = self.parts.carousel.read(cx);
        let mut alerts = Vec::new();
        if let Some(notice) = &carousel.config_notice {
            alerts.push(warn(&notice.title, &notice.detail));
        }
        if self.preview().is_none() && carousel.playback_art_unavailable() {
            alerts.push(warn(
                "Wallpaper unavailable",
                "Open Settings to check the image or choose another.",
            ));
        }
        let board = self.parts.board.read(cx);
        for feed in board.status_feeds() {
            let (freshness, next_change) = board.feed_freshness(feed);
            if let Some(change) = next_change {
                self.redraw.redraw_after(change);
            }
            alerts.extend(feed_alert(s, theme, feed, freshness, &self.redraw));
        }
        alerts
    }

    /// Render the clock and live feed cards in the wallpaper's layout.
    pub(super) fn dashboard_content(
        &self,
        page: &Page,
        layout: StatusLayout,
        now: OffsetDateTime,
        reveal: Option<FeedId>,
        cx: &Context<Self>,
    ) -> Div {
        let s: Scale = &|value| layout.scale(value);
        let style = page.style;
        let clock = status_clock(s, style, now, cx.global::<DisplayFormats>().clock);
        let notices = status_column().w_full().gap(s(8.)).children(self.alerts(
            s,
            StatusTheme(style.palette),
            cx,
        ));
        let page = PageCards {
            page,
            layout,
            s,
            reveal,
        };
        let arrangement = style.arrangement;
        #[cfg(debug_assertions)]
        let arrangement = qa_corner_arrangement().unwrap_or(arrangement);
        match arrangement {
            StyleArrangement::Band => self.band_content(&page, clock, notices, cx),
            StyleArrangement::Sides { left, right } => {
                self.sides_content(&page, clock.child(notices), [left, right], cx)
            }
        }
        .relative()
        .size_full()
        .p(s(SCREEN_PADDING))
    }

    /// Band arrangement: the clock and the notices at the top, all panels in
    /// a band at the bottom.
    fn band_content(
        &self,
        page: &PageCards<'_>,
        clock: Div,
        notices: Div,
        cx: &Context<Self>,
    ) -> Div {
        let s = page.s;
        let mut hosts = Vec::new();
        let mut services = Vec::new();
        let mut others = Vec::new();
        for (feed, card) in self.feed_cards(page, true, cx) {
            let column = match &feed.spec.collector {
                StatusCollector::Glances(_)
                | StatusCollector::Local(_)
                | StatusCollector::TailnetHost(_) => &mut hosts,
                StatusCollector::Kuma(_) | StatusCollector::Usage(_) => &mut services,
                StatusCollector::Scrutiny(_) | StatusCollector::Tailscale(_) => &mut others,
            };
            column.push((feed.id, card));
        }
        let (second_host, host_grow) = if hosts.len() == 2 {
            (hosts.split_off(1), 1.)
        } else {
            (Vec::new(), 1.3)
        };
        // Each stack keeps its scroll handle when the number of host columns changes.
        let columns = [
            (0, hosts, host_grow),
            (1, second_host, 1.),
            (2, services, 1.),
            (3, others, 1.),
        ];
        let columns = columns
            .into_iter()
            .filter(|(_, cards, _)| !cards.is_empty());
        let band =
            columns.map(|(index, cards, grow)| page.card_stack(panel_column(grow), index, cards));
        let top = div()
            .flex_1()
            .min_h_0()
            .flex()
            .justify_between()
            .items_start()
            .gap(s(32.))
            .child(clock)
            .child(
                notices
                    .w(relative(0.5))
                    .items_end()
                    .pt(self.permanent_controls_space(s, cx)),
            );
        status_column().gap(s(24.)).child(top).child(
            div()
                .h(s(page.layout.panel_area))
                .flex()
                .gap(s(PANEL_GAP))
                .children(band),
        )
    }

    /// Side arrangement: one column area at each edge, the middle free for
    /// the art. `clock` holds the clock and the notices.
    fn sides_content(
        &self,
        page: &PageCards<'_>,
        clock: Div,
        [left, right]: [StyleArea; 2],
        cx: &Context<Self>,
    ) -> Div {
        let s = page.s;
        let (hosts, others): (Vec<_>, Vec<_>) = self
            .feed_cards(page, false, cx)
            .into_iter()
            .partition(|(feed, _)| feed.spec.collector.is_host_collector());
        let ids = |cards: Vec<(&StatusFeed, AnyElement)>| -> Vec<StackCard> {
            cards
                .into_iter()
                .map(|(feed, card)| (feed.id, card))
                .collect()
        };
        let (mut hosts, mut others, mut clock) = (ids(hosts), ids(others), Some(clock));
        // The left area takes its groups first. The right area gets the rest.
        let mut side = |area: StyleArea| {
            if area.width <= 0. {
                return None;
            }
            let mut area_clock = area.clock.and_then(|anchor| Some((anchor, clock.take()?)));
            // The clock stands on the host column, or alone.
            let with_clock = area
                .groups
                .iter()
                .position(|group| *group == PanelGroup::Hosts);
            let mut columns: Vec<_> = area
                .groups
                .iter()
                .enumerate()
                .map(|(index, group)| {
                    let clock = area_clock.take_if(|_| index == with_clock.unwrap_or(0));
                    let (stack, cards, grow) = match group {
                        PanelGroup::Hosts => (0, std::mem::take(&mut hosts), 1.),
                        PanelGroup::Others => (1, std::mem::take(&mut others), OTHERS_COLUMN_GROW),
                    };
                    let stack = (!cards.is_empty()).then(|| {
                        let column = status_column().w_full().min_h_0().flex_shrink(1.);
                        page.card_stack(column, stack, cards)
                    });
                    side_column(s, clock, stack, area.panels, grow)
                })
                .collect();
            if area_clock.is_some() {
                columns.push(side_column(s, area_clock, None, area.panels, 1.));
            }
            Some((area, columns))
        };
        let (left, right) = (side(left), side(right));
        let area = |(area, columns): (StyleArea, Vec<Div>)| {
            div()
                .flex_none()
                .w(s(side_area_width(page.layout, area)))
                .h_full()
                .flex()
                .gap(s(PANEL_GAP))
                .children(columns)
        };
        // Groups go from the outer edge inward.
        let right = right.map(|(area, mut columns)| {
            columns.reverse();
            (area, columns)
        });
        div()
            .flex()
            .gap(s(PANEL_GAP))
            .children(left.map(area))
            .child(div().flex_1())
            .children(right.map(|right| area(right).pt(self.permanent_controls_space(s, cx))))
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

/// A feed and its card.
type StackCard = (FeedId, AnyElement);

impl PageCards<'_> {
    /// Put cards in `column`. They scroll when they are higher than the column.
    fn card_stack(&self, column: Div, index: usize, cards: Vec<StackCard>) -> Div {
        let scroll = &self.page.scrolls[index];
        let revealed = cards
            .iter()
            .position(|(feed, _)| Some(*feed) == self.reveal);
        if let Some(card) = revealed {
            scroll.scroll_to_item(card);
        }
        let mark = StatusTheme(self.page.style.palette).clock().opacity(0.35);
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
            .child(scroll_mark(self.s, scroll.clone(), mark))
    }
}

/// Bar in the gap beside a stack with hidden cards, at the scroll position. It
/// always shows, because a card can hide completely.
fn scroll_mark(s: Scale, scroll: ScrollHandle, color: Hsla) -> impl IntoElement {
    let shape = dashboard_scroll_bar(s, 5.);
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            if let Some(bar) = shape.scroll_bar_bounds(&scroll) {
                window.paint_quad(fill(bar, color).corner_radii(shape.width / 2.));
            }
        },
    )
    .absolute()
}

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
    s: Scale,
    clock: Option<(StyleAnchor, Div)>,
    stack: Option<Div>,
    anchor: StyleAnchor,
    grow: f32,
) -> Div {
    let column = panel_column(grow);
    let Some((anchor, clock)) = clock else {
        return column
            .children(stack)
            .when(anchor == StyleAnchor::Bottom, Styled::justify_end);
    };
    let clock = Some(clock.flex_none());
    let blocks = match anchor {
        StyleAnchor::Top => [clock, stack],
        StyleAnchor::Bottom => [stack, clock],
    };
    // The two blocks stand at opposite edges. A clock alone stands at its own.
    let alone = blocks.iter().flatten().count() == 1;
    column
        .gap(s(48.))
        .justify_between()
        .when(alone && anchor == StyleAnchor::Bottom, Styled::justify_end)
        .children(blocks.into_iter().flatten())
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
