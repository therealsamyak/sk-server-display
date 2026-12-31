use super::layout::{
    DETAIL_FRAME_GAP, DETAIL_FRAME_PADDING, TITLE_ROW_HEIGHT, USAGE_FRAME_GAP, USAGE_FRAME_PADDING,
};
use super::{FeedBtopRequested, FeedDetailsClosed, FeedPanelView, FeedView};
use crate::dashboard::elements::{
    centered_row, dashboard_scroll_bar, outlined_panel_button, panel_button, status_column,
    status_text,
};
use crate::dashboard::service_history::service_summary_strip;
use crate::dashboard::theme::{Scale, StatusTheme};
use crate::metrics::{FeedData, FeedFreshness, StatusCollector};
use crate::scroll_bar::scroll_bar;
use gpui::{
    AnyElement, App, ClickEvent, Div, EventEmitter, FontWeight, Hsla, WeakEntity, Window, div,
    prelude::*,
};

/// Panel frame: title, one header fact or the freshness state, and body.
pub(super) fn feed_panel(
    s: Scale,
    view: &FeedView,
    header_fact: Option<String>,
    body: AnyElement,
    compact: bool,
) -> Div {
    let history = match view.reading() {
        Some(FeedData::Services(services)) if compact && !services.is_empty() => {
            let theme = StatusTheme(view.style.palette);
            Some(service_summary_strip(s, theme, services, view.dim()))
        }
        _ => None,
    };
    summary_panel(s, view, history, header_fact, body, compact)
}

/// Panel frame with a small graph between the title and the header fact.
pub(super) fn summary_panel(
    s: Scale,
    view: &FeedView,
    history: Option<Div>,
    header_fact: Option<String>,
    body: AnyElement,
    compact: bool,
) -> Div {
    let theme = StatusTheme(view.style.palette);
    let is_usage = matches!(view.feed.spec.collector, StatusCollector::Usage(_));
    let (padding, gap) = if compact {
        (12., 8.)
    } else if is_usage {
        (USAGE_FRAME_PADDING, USAGE_FRAME_GAP)
    } else {
        (DETAIL_FRAME_PADDING, DETAIL_FRAME_GAP)
    };
    let (state_text, state_color) = match view.freshness {
        FeedFreshness::Waiting => (Some("connecting".to_string()), theme.info()),
        FeedFreshness::Live => (header_fact, theme.muted()),
        FeedFreshness::Stale => (
            view.feed
                .last_success_age()
                .map(|age| format!("stale {}", view.redraw.status_age_text(age))),
            theme.warn(),
        ),
        FeedFreshness::Offline => (Some("offline".to_string()), theme.bad()),
    };
    let kind = view.style.kind;
    let border = match view.freshness {
        FeedFreshness::Stale => theme.warn().opacity(0.7),
        FeedFreshness::Offline => theme.bad().opacity(0.7),
        _ => theme.panel_border(),
    };
    let spec = &view.feed.spec;
    let show_source = view.close_details.is_some()
        && !matches!(
            spec.collector,
            StatusCollector::Kuma(_) | StatusCollector::Usage(_)
        );
    let open_btop = view
        .close_details
        .as_ref()
        .filter(|_| {
            spec.collector.shows_host_btop() && matches!(view.reading(), Some(FeedData::Host(_)))
        })
        .map(|panel| {
            let button = panel_button(s, "open-btop", TITLE_ROW_HEIGHT);
            outlined_panel_button(button, theme, s(kind.radius))
                .on_click(detail_click(panel.clone(), FeedBtopRequested))
                .child("btop")
        });
    let close = view.close_details.as_ref().map(|panel| {
        panel_button(s, "collapse-feed-card", TITLE_ROW_HEIGHT)
            .justify_center()
            .hover(|button| button.underline())
            .on_click(detail_click(panel.clone(), FeedDetailsClosed))
            .child("Done")
    });
    let header = centered_row()
        .gap(s(12.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                // The graph gives way to the complete title.
                .when(is_usage, |title| {
                    title.flex_basis(gpui::auto()).flex_shrink_0()
                })
                .font_family(kind.title_family)
                .text_size(s(17.))
                .when(kind.title_semibold, |title| {
                    title.font_weight(FontWeight::SEMIBOLD)
                })
                .truncate()
                .child(spec.title.clone()),
        )
        .children(show_source.then(|| {
            status_text(s(13.), theme.muted())
                .flex_none()
                .child(spec.source)
        }))
        .children(history)
        .children(state_text.map(|text| {
            status_text(s(14.), state_color)
                .min_w_0()
                .truncate()
                .child(text)
        }))
        .children(open_btop)
        .children(close);
    let mut background = theme.panel();
    if view.close_details.is_some() {
        background.a = 1.;
    }
    status_column()
        .size_full()
        .gap(s(gap))
        .p(s(padding))
        .rounded(s(kind.radius))
        .bg(background)
        .border_1()
        .border_color(border)
        .overflow_hidden()
        .child(header)
        .child(body)
        .children(view.detail_scroll.map(|scroll| {
            // In the padding of the card, so that it covers no text.
            let shape = dashboard_scroll_bar(s, 5.);
            scroll_bar("feed-detail-scroll-bar", scroll, shape, theme.muted())
        }))
}

fn detail_click<E: Clone + 'static>(
    panel: WeakEntity<FeedPanelView>,
    event: E,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static
where
    FeedPanelView: EventEmitter<E>,
{
    move |_, _, cx| {
        if let Err(error) = panel.update(cx, |_, cx| cx.emit(event.clone())) {
            log::debug!("feed details already closed: {error:#}");
        }
    }
}

/// Body for a feed without data: waiting, or offline with the error.
/// A compact card has room for one line under its title, and its header
/// already says connecting or offline, so it shows only the poll error.
pub(super) fn empty_body(s: Scale, view: &FeedView, compact: bool) -> AnyElement {
    let theme = StatusTheme(view.style.palette);
    if compact && let Some(error) = compact_poll_error(s, view) {
        return error.into_any_element();
    }
    let text = match view.freshness {
        FeedFreshness::Offline => "No data",
        _ => "Waiting for data",
    };
    status_column()
        .flex_1()
        .justify_center()
        .gap(s(4.))
        .child(status_text(s(16.), theme.muted()).child(text))
        .children(
            view.feed
                .last_poll_error()
                .map(|error| status_text(s(13.), theme.faint()).child(error.to_string())),
        )
        .into_any_element()
}

/// Last poll error of a compact card without data, on one line. The line
/// cuts the start of a long error, as the end names the cause.
pub(super) fn compact_poll_error(s: Scale, view: &FeedView) -> Option<Div> {
    let theme = StatusTheme(view.style.palette);
    view.feed.last_poll_error().map(|error| {
        div()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis_start()
            .text_size(s(13.))
            .text_color(theme.muted())
            .child(error.split_whitespace().collect::<Vec<_>>().join(" "))
    })
}

pub(super) fn value_color(theme: StatusTheme, dim: bool) -> Hsla {
    if dim { theme.muted() } else { theme.text() }
}

pub(super) fn status_dot(s: Scale, color: Hsla) -> Div {
    div().flex_none().size(s(8.)).rounded(s(4.)).bg(color)
}

/// List row with a state dot and a name that leaves room for trailing details.
pub(super) fn list_row(s: Scale, color: Hsla, name: String, text_color: Option<Hsla>) -> Div {
    centered_row()
        .gap(s(10.))
        .text_size(s(14.))
        .child(status_dot(s, color))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .when_some(text_color, |text, color| text.text_color(color))
                .child(name),
        )
}
