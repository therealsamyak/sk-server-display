//! Coding agent usage card: a small graph, or a compact version of the usage
//! page of T3 Code when expanded.

use gpui::{ClickEvent, Div, FontWeight, Hsla, SharedString, div, prelude::*, relative, rgb};

use super::{ExpandedPanel, FeedView, PANEL_LINE_HEIGHT, PanelMode};
use crate::dashboard::elements::{
    centered_row, colored, panel_button, rest_of_row, scroll_area, status_column, status_text,
};
use crate::dashboard::theme::{Scale, StatusTheme};
use crate::metrics::agent_usage::{Tokens, UsageRange, UsageReading, UsageSummary, range_total};
use chart::{CHART_HEIGHT, MIN_CHART_HEIGHT, Series, daily_chart, usage_sparkline};

mod chart;

const CLAUDE_COLOR: u32 = 0xd97757;
const ANTIGRAVITY_COLOR: u32 = 0x8c7bd1;
const OTHER_COLOR: u32 = 0x5b9bbd;
/// Highest lightness of a provider color on a light card, where it is also text.
const LIGHT_CARD_LIGHTNESS: f32 = 0.42;

const SECTION_GAP: f32 = 5.;
const RANGE_BUTTON_HEIGHT: f32 = 22.;
const RANGE_PADDING: f32 = 2.;
const LABEL_SIZE: f32 = 12.;
const SUMMARY_LINE_HEIGHT: f32 = 1.15;
const LEGEND_SIZE: f32 = 11.;
const ROW_GAP: f32 = 6.;
const TYPE_BAR_HEIGHT: f32 = 6.;
const TYPE_BAR_GAP: f32 = 4.;
const LEGEND_ROW_GAP: f32 = 3.;

// Reserve the summary and breakdown rows across ranges. The plot absorbs height changes.
const SUMMARY_HEIGHT: f32 = 3. * LABEL_SIZE * SUMMARY_LINE_HEIGHT;
const BREAKDOWN_HEIGHT: f32 =
    TYPE_BAR_HEIGHT + TYPE_BAR_GAP + 2. * LEGEND_SIZE * PANEL_LINE_HEIGHT + LEGEND_ROW_GAP;
const DETAIL_WITHOUT_CHART: f32 =
    RANGE_BUTTON_HEIGHT + 2. * RANGE_PADDING + 3. * SECTION_GAP + SUMMARY_HEIGHT + BREAKDOWN_HEIGHT;
pub(super) const USAGE_DETAIL_HEIGHT: f32 = DETAIL_WITHOUT_CHART + CHART_HEIGHT;

/// Four digits at most, such as `99.99B`, `11M` or `470M`.
fn tokens(count: u64) -> String {
    for (unit, suffix) in [(1_000_000_000, "B"), (1_000_000, "M"), (1_000, "K")] {
        // Values that round up to the next unit use that unit.
        if count >= unit - unit / 2_000 {
            let value = count as f64 / unit as f64;
            if value >= 100. {
                return format!("{value:.0}{suffix}");
            }
            let text = format!("{value:.2}");
            let text = text.trim_end_matches('0').trim_end_matches('.');
            return format!("{text}{suffix}");
        }
    }
    count.to_string()
}

fn percent(count: u64, total: u64) -> String {
    let percent = count as f64 * 100. / total.max(1) as f64;
    if percent > 0. && percent < 0.1 {
        "<0.1%".into()
    } else {
        format!("{percent:.1}%")
    }
}

/// Providers with usage in display order. Tokens without one of the
/// named providers form their own series.
fn provider_series(text: Hsla, data: &UsageSummary) -> Vec<Series> {
    let provider_color = |color: u32| {
        let color = Hsla::from(rgb(color));
        let limit = if text.l < 0.5 {
            LIGHT_CARD_LIGHTNESS
        } else {
            1.
        };
        Hsla {
            l: color.l.min(limit),
            ..color
        }
    };
    let mut other = data.days.clone();
    for days in [&data.codex, &data.claude, &data.antigravity] {
        for (other, count) in other.iter_mut().zip(days) {
            *other = other.saturating_sub(*count);
        }
    }
    let mut series = vec![
        ("Codex", text, data.codex.clone()),
        ("Claude", provider_color(CLAUDE_COLOR), data.claude.clone()),
        // The full name does not fit beside the others on a narrow card.
        (
            "Gemini",
            provider_color(ANTIGRAVITY_COLOR),
            data.antigravity.clone(),
        ),
    ];
    series.retain(|(_, _, days)| range_total(days) > 0);
    let name = if series.is_empty() {
        ALL_MODELS
    } else {
        "Other"
    };
    series.push((name, provider_color(OTHER_COLOR), other));
    series
        .into_iter()
        .filter(|(_, _, days)| range_total(days) > 0)
        .map(|(name, color, days)| Series { name, color, days })
        .collect()
}

/// Name of the only series when no token has a known provider.
const ALL_MODELS: &str = "All models";

fn usage_note(reading: &UsageReading, data: &UsageSummary) -> Option<&'static str> {
    if matches!(reading, UsageReading::Local(_)) && data.incomplete {
        Some("Some local session records could not be verified.")
    } else if range_total(&data.days) == 0 {
        Some("No usage in this range")
    } else {
        None
    }
}

pub(super) fn usage_panel(
    view: &FeedView,
    range: UsageRange,
    reading: Option<&UsageReading>,
) -> Div {
    match view.mode {
        PanelMode::Card { .. } => {
            let data = reading.and_then(|reading| reading.summary().ok());
            let Some(data) = data else {
                let fact = format!("Unavailable · {}", range.label());
                return view.panel_frame(None, Some(fact), None);
            };
            let period = match data.hourly_start {
                Some(_) => "Past 24h".into(),
                None => format!("{} days", data.days.len()),
            };
            let fact = format!("{} · {period}", tokens(range_total(&data.days)));
            let graph = usage_sparkline(view, provider_series(view.theme.text(), data));
            view.panel_frame(Some(graph), Some(fact), None)
        }
        PanelMode::Expanded(expanded) => {
            let message = |text: &'static str| {
                status_column()
                    .child(status_text((view.s)(LABEL_SIZE), view.theme.muted()).child(text))
            };
            let content = match reading.map(|reading| (reading, reading.summary())) {
                Some((reading, Ok(data))) => {
                    usage_details(view, data, usage_note(reading, data), expanded)
                }
                Some((_, Err(error))) => message(error),
                None => message("Loading usage…"),
            };
            let column = status_column()
                .h_full()
                .min_h((view.s)(DETAIL_WITHOUT_CHART + MIN_CHART_HEIGHT))
                .gap((view.s)(SECTION_GAP))
                .child(centered_row().flex_none().child(range_switch(view, range)))
                .child(content);
            let body = scroll_area("expanded-usage", &expanded.scroll).child(column);
            view.panel_frame(None, None, Some(body.into_any_element()))
        }
    }
}

fn range_switch(view: &FeedView, range: UsageRange) -> Div {
    let (s, theme) = (view.s, view.theme);
    let buttons = UsageRange::ALL.map(|choice| {
        panel_button(s, choice.label(), RANGE_BUTTON_HEIGHT)
            .rounded(s(6.))
            .aria_label(choice.label())
            .text_color(theme.muted())
            .hover(move |button| button.text_color(theme.text()))
            .when(choice == range, |button| {
                button.bg(theme.panel()).text_color(theme.text())
            })
            .on_click(view.on_panel(move |panel, _: &ClickEvent, cx| {
                panel.select_usage_day(None, cx);
                let board = panel.board.clone();
                board.update(cx, |board, cx| board.choose_usage_range(choice, cx));
            }))
            .child(choice.label())
    });
    centered_row()
        .flex_none()
        .gap(s(2.))
        .p(s(RANGE_PADDING))
        .rounded(s(8.))
        .bg(theme.track())
        .children(buttons)
}

fn usage_details(
    view: &FeedView,
    data: &UsageSummary,
    note: Option<&'static str>,
    expanded: &ExpandedPanel,
) -> Div {
    let (s, theme) = (view.s, view.theme);
    let series = provider_series(theme.text(), data);
    let types = data.tokens.filter(|types| types.total() > 0);
    let breakdown = status_column()
        .min_h(s(BREAKDOWN_HEIGHT))
        .flex_none()
        .children(types.map(|types| token_type_bar(s, theme, types)))
        .children(note.map(|note| status_text(s(LABEL_SIZE), theme.muted()).child(note)));
    status_column()
        .flex_1()
        .min_h_0()
        .gap(s(SECTION_GAP))
        .child(usage_summary_row(
            s,
            theme,
            range_total(&data.days),
            &series,
        ))
        .child(daily_chart(view, series, data, expanded.usage_day))
        .child(breakdown)
}

/// Range total, then the name, tokens and share of each provider. Every part
/// has its own line, so four providers fit on the narrowest card.
fn usage_summary_row(s: Scale, theme: StatusTheme, total: u64, series: &[Series]) -> Div {
    let strong = |text: SharedString| div().font_weight(FontWeight::SEMIBOLD).child(text);
    let named = series.iter().filter(|series| series.name != ALL_MODELS);
    let providers = named.map(|series| {
        let count = range_total(&series.days);
        status_column()
            .flex_none()
            .flex_grow(1.)
            .items_center()
            .child(strong(series.name.into()).text_color(series.color))
            .child(strong(tokens(count).into()))
            .child(colored(theme.muted(), percent(count, total)))
    });
    centered_row()
        .h(s(SUMMARY_HEIGHT))
        .flex_none()
        .text_size(s(LABEL_SIZE))
        .line_height(relative(SUMMARY_LINE_HEIGHT))
        .gap(s(ROW_GAP))
        .child(
            strong(tokens(total).into())
                .flex_none()
                .text_size(s(23.))
                .line_height(relative(1.)),
        )
        .children(providers)
}

/// Segmented bar of the range by token type, with its legend in two columns.
fn token_type_bar(s: Scale, theme: StatusTheme, types: Tokens) -> Div {
    let sum = types.total() as f32;
    let mut types = vec![
        ("Input", types.input, theme.text().opacity(0.6)),
        ("Cache read", types.cached, theme.text().opacity(0.25)),
        ("Cache write", types.written, theme.text().opacity(0.4)),
        ("Output", types.output, theme.text()),
    ];
    types.retain(|(_, count, _)| *count > 0);
    let bar = types.iter().map(|(_, count, color)| {
        div()
            .h_full()
            .min_w(s(3.))
            .flex_basis(relative(*count as f32 / sum))
            .flex_shrink(1.)
            .bg(*color)
    });
    let legend = types.iter().map(|(name, count, color)| {
        centered_row()
            .gap(s(ROW_GAP))
            .child(div().flex_none().size(s(8.)).rounded(s(2.)).bg(*color))
            .child(rest_of_row(*name).text_color(theme.muted()))
            .child(tokens(*count))
    });
    status_column()
        .gap(s(TYPE_BAR_GAP))
        .child(
            div()
                .flex()
                .gap(s(2.))
                .h(s(TYPE_BAR_HEIGHT))
                .rounded(s(TYPE_BAR_HEIGHT / 2.))
                .overflow_hidden()
                .children(bar),
        )
        .child(
            div()
                .grid()
                .grid_cols(2)
                .gap_x(s(12.))
                .gap_y(s(LEGEND_ROW_GAP))
                .text_size(s(LEGEND_SIZE))
                .children(legend),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::agent_usage::UsageHistory;

    fn summary([codex, claude, antigravity]: [u64; 3], incomplete: bool) -> UsageSummary {
        UsageSummary {
            hourly_start: None,
            history: UsageHistory::Local,
            start: time::macros::date!(2026 - 12 - 19),
            days: vec![10; 7],
            codex: vec![codex; 7],
            claude: vec![claude; 7],
            antigravity: vec![antigravity; 7],
            tokens: None,
            incomplete,
        }
    }

    #[test]
    fn only_local_read_errors_warn_about_unreadable_sessions() {
        let data = summary([1, 0, 0], true);
        let local = UsageReading::Local(data.clone());
        assert!(usage_note(&local, &data).is_some());
        let proxy = UsageReading::Proxy(Ok(data.clone()));
        assert_eq!(usage_note(&proxy, &data), None);
    }

    #[test]
    fn abbreviates_token_counts() {
        for (count, text) in [
            (0, "0"),
            (999, "999"),
            (1_840_000, "1.84M"),
            (11_000_000, "11M"),
            (120_000_000, "120M"),
            (99_990_000_000, "99.99B"),
            (99_999_000_000, "100B"),
            (456_700, "457K"),
            (999_999, "1M"),
        ] {
            assert_eq!(tokens(count), text);
        }
    }

    #[test]
    fn tokens_without_a_known_provider_get_their_own_series() {
        for (named, expected) in [
            (
                [2, 4, 1],
                &[("Codex", 2), ("Claude", 4), ("Gemini", 1), ("Other", 3)][..],
            ),
            ([4, 6, 0], &[("Codex", 4), ("Claude", 6)]),
            ([0, 0, 4], &[("Gemini", 4), ("Other", 6)]),
            ([0, 0, 0], &[(ALL_MODELS, 10)]),
        ] {
            let series = provider_series(gpui::white(), &summary(named, false));
            let series: Vec<_> = series.iter().map(|one| (one.name, one.days[0])).collect();
            assert_eq!(series, expected);
        }
    }
}
