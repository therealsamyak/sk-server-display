use super::layout::{TITLE_ROW_HEIGHT, frame_spacing};
use super::{FeedBtopRequested, FeedDetailsClosed, FeedView, PanelMode};
use crate::dashboard::elements::{
    centered_row, dashboard_scroll_bar, missing_data_note, outlined_panel_button, panel_button,
    rest_of_row, status_column, status_text,
};
use crate::dashboard::theme::Scale;
use crate::metrics::{FeedData, FeedFreshness, StatusCollector};
use crate::platform::BatteryReading;
use crate::scroll_bar::scroll_bar;
use gpui::{AnyElement, ClickEvent, Div, FontWeight, Hsla, div, prelude::*};

impl FeedView<'_> {
    /// Panel frame: title, small graph, one header fact or the freshness state,
    /// and body. Without a body, the header is in the middle of the card.
    pub(super) fn panel_frame(
        &self,
        graph: Option<Div>,
        fact: Option<String>,
        body: Option<AnyElement>,
    ) -> Div {
        let (s, theme) = (self.s, self.theme);
        let (state, state_color, border) = match self.freshness {
            FeedFreshness::Waiting => (
                Some("connecting".into()),
                theme.info(),
                theme.panel_border(),
            ),
            FeedFreshness::Live => (fact, theme.muted(), theme.panel_border()),
            FeedFreshness::Stale => {
                let age = self.feed.last_success_age();
                let text = age.map(|age| format!("stale {}", self.redraw.status_age_text(age)));
                (text, theme.warn(), theme.warn().opacity(0.7))
            }
            FeedFreshness::Offline => (
                Some("offline".into()),
                theme.bad(),
                theme.bad().opacity(0.7),
            ),
        };
        let state = state.map(|text| {
            status_text(s(14.), state_color)
                .min_w_0()
                .truncate()
                .child(text)
        });
        let header = centered_row()
            .gap(s(12.))
            .child(self.title())
            .when(matches!(self.mode, PanelMode::Expanded(_)), |header| {
                header.children(self.source())
            })
            .children(graph)
            .children(state);
        let (padding, gap) = frame_spacing(&self.feed.spec.collector, self.mode);
        let frame = status_column()
            .size_full()
            .gap(s(gap))
            .p(s(padding))
            .rounded(s(self.style.kind.radius))
            .bg(theme.panel())
            .border_1()
            .border_color(border)
            .overflow_hidden()
            .when(body.is_none(), Styled::justify_center);
        match self.mode {
            PanelMode::Card { .. } => frame.child(header).children(body),
            PanelMode::Expanded(expanded) => frame
                .bg(theme.panel().alpha(1.))
                .child(
                    header
                        .children(self.btop_button())
                        .child(self.done_button()),
                )
                .children(body)
                .child(scroll_bar(
                    "feed-detail-scroll-bar",
                    &expanded.scroll,
                    // In the padding of the card, so that it covers no text.
                    dashboard_scroll_bar(s, 5.),
                    theme.muted(),
                )),
        }
    }

    fn title(&self) -> Div {
        let kind = self.style.kind;
        let is_usage = matches!(self.feed.spec.collector, StatusCollector::Usage(_));
        rest_of_row(self.feed.spec.title.clone())
            // The usage graph gives way to the complete title.
            .when(is_usage, |title| {
                title.flex_basis(gpui::auto()).flex_shrink_0()
            })
            .font_family(kind.title_family)
            .text_size((self.s)(17.))
            .when(kind.title_semibold, |title| {
                title.font_weight(FontWeight::SEMIBOLD)
            })
    }

    /// Where a host gets its metrics. The other expanded cards have one source.
    fn source(&self) -> Option<Div> {
        let spec = &self.feed.spec;
        spec.collector.is_host_collector().then(|| {
            status_text((self.s)(13.), self.theme.muted())
                .flex_none()
                .child(spec.source)
        })
    }

    fn btop_button(&self) -> Option<impl IntoElement> {
        let shows_btop = self.feed.spec.collector.shows_host_btop()
            && matches!(self.reading(), Some(FeedData::Host(_)));
        shows_btop.then(|| {
            let button = panel_button(self.s, "open-btop", TITLE_ROW_HEIGHT);
            outlined_panel_button(button, self.theme, (self.s)(self.style.kind.radius))
                .on_click(self.on_panel(|_, _: &ClickEvent, cx| cx.emit(FeedBtopRequested)))
                .child("btop")
        })
    }

    fn done_button(&self) -> impl IntoElement {
        panel_button(self.s, "collapse-feed-card", TITLE_ROW_HEIGHT)
            .justify_center()
            .hover(Styled::underline)
            .on_click(self.on_panel(|_, _: &ClickEvent, cx| cx.emit(FeedDetailsClosed)))
            .child("Done")
    }

    /// Panel of a feed that waits for its first reading or is offline. The header
    /// says which. A card with one line under its title shows the poll error.
    pub(super) fn panel_without_data(&self) -> Div {
        let error = self.feed.last_poll_error();
        let error_line = error.map(|error| {
            status_text((self.s)(13.), self.theme.muted())
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                // The end of a long error names the cause.
                .text_ellipsis_start()
                .child(error.split_whitespace().collect::<Vec<_>>().join(" "))
        });
        let text = match self.freshness {
            FeedFreshness::Offline => "No data",
            FeedFreshness::Waiting | FeedFreshness::Live | FeedFreshness::Stale => {
                "Waiting for data"
            }
        };
        let note = missing_data_note(self.s, self.theme, text, error);
        let body = match (&self.feed.spec.collector, self.mode) {
            (StatusCollector::Kuma(_), PanelMode::Card { .. }) => None,
            (StatusCollector::Glances(_) | StatusCollector::Local(_), PanelMode::Card { .. }) => {
                self.battery_label().or(error_line)
            }
            (StatusCollector::TailnetHost(_), _) => error_line.or(Some(note)),
            _ => Some(note),
        };
        self.panel_frame(None, None, body.map(IntoElement::into_any_element))
    }

    pub(super) fn battery_reading(&self) -> Option<&BatteryReading> {
        self.battery?.battery_reading()
    }

    pub(super) fn battery_label(&self) -> Option<Div> {
        let label = self.battery_reading()?.label.clone();
        let text = status_text((self.s)(13.), self.theme.text());
        Some(text.truncate().child(label))
    }
}

pub(super) fn status_dot(s: Scale, color: Hsla) -> Div {
    div().flex_none().size(s(8.)).rounded(s(4.)).bg(color)
}

/// List row with a state dot and a name that leaves room for trailing details.
pub(super) fn list_row(s: Scale, dot: Hsla, name: String) -> Div {
    centered_row()
        .gap(s(10.))
        .text_size(s(14.))
        .child(status_dot(s, dot))
        .child(rest_of_row(name))
}
