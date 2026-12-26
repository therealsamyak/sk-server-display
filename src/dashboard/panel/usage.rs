//! Coding agent usage card: a small graph, or a compact version of the usage
//! page of T3 Code when expanded.

use gpui::{AnyElement, Div, FontWeight, Hsla, WeakEntity, div, prelude::*, relative, rgb};

use super::frame::{empty_body, feed_panel, status_dot, summary_panel};
use super::{FeedPanelView, FeedView, PANEL_LINE_HEIGHT};
use crate::dashboard::elements::{centered_row, panel_button, status_column, status_text};
use crate::dashboard::theme::{Scale, StatusTheme};
use crate::metrics::FeedData;
use crate::metrics::agent_usage::{Tokens, UsageReading, UsageSource, UsageSummary, week_total};
use chart::{CHART_HEIGHT, Series, daily_chart, usage_sparkline};

mod chart;

const CLAUDE_COLOR: u32 = 0xd97757;
const OTHER_COLOR: u32 = 0x5b9bbd;

const SECTION_GAP: f32 = 14.;
const TOTAL_SIZE: f32 = 30.;
const TOTAL_LINE_HEIGHT: f32 = 1.1;
const LABEL_SIZE: f32 = 12.;
const PROVIDER_SIZE: f32 = 14.;
const ROW_GAP: f32 = 8.;
const TYPE_BAR_HEIGHT: f32 = 8.;
const LEGEND_ROW_GAP: f32 = 6.;

/// Three significant digits at most, such as `8.72M` or `11M`.
fn tokens(count: u64) -> String {
    for (unit, suffix) in [(1_000_000_000, "B"), (1_000_000, "M"), (1_000, "K")] {
        // Values that round up to the next unit use that unit.
        if count >= unit - unit / 2_000 {
            let value = count as f64 / unit as f64;
            let digits = match value {
                100.0.. => 0,
                10.0.. => 1,
                _ => 2,
            };
            let text = format!("{value:.digits$}");
            let text = if text.contains('.') {
                text.trim_end_matches('0').trim_end_matches('.')
            } else {
                &text
            };
            return format!("{text}{suffix}");
        }
    }
    count.to_string()
}

fn percent(count: u64, total: u64) -> String {
    let percent = count as f64 * 100. / total.max(1) as f64;
    if percent > 0. && percent < 0.1 {
        return "<0.1%".to_owned();
    }
    format!("{percent:.1}%")
}

/// Providers with usage, largest first. Tokens that a proxy does not assign to
/// Codex or Claude Code form their own series.
fn provider_series(codex: Hsla, data: &UsageSummary) -> Vec<Series> {
    let mut other = data.days;
    for ((other, codex), claude) in other.iter_mut().zip(data.codex).zip(data.claude) {
        *other = other.saturating_sub(codex.saturating_add(claude));
    }
    let known = week_total(&data.codex) > 0 || week_total(&data.claude) > 0;
    let other_name = if known { "Other" } else { "All models" };
    let mut series: Vec<Series> = [
        ("Codex", codex, data.codex),
        ("Claude Code", rgb(CLAUDE_COLOR).into(), data.claude),
        (other_name, rgb(OTHER_COLOR).into(), other),
    ]
    .into_iter()
    .map(|(name, color, days)| Series { name, color, days })
    .filter(|series| week_total(&series.days) > 0)
    .collect();
    series.sort_by_key(|series| std::cmp::Reverse(week_total(&series.days)));
    series
}

/// Token types with a count, in the order of the bar.
fn token_types(theme: StatusTheme, types: Tokens) -> Vec<(&'static str, u64, Hsla)> {
    let mut types = vec![
        ("Input", types.input, theme.text().opacity(0.6)),
        ("Cache read", types.cached, theme.text().opacity(0.25)),
        ("Cache write", types.written, theme.text().opacity(0.4)),
        ("Output", types.output, theme.text()),
    ];
    types.retain(|(_, count, _)| *count > 0);
    types
}

fn usage_note(data: &UsageSummary) -> Option<&'static str> {
    if data.incomplete {
        Some("Partial data. Some records could not be read.")
    } else if week_total(&data.days) == 0 {
        Some("No usage in the last seven days")
    } else {
        None
    }
}

/// Height of the expanded card body, in design pixels.
pub(super) fn usage_detail_height(reading: &UsageReading, chosen: Option<UsageSource>) -> f32 {
    let label = LABEL_SIZE * PANEL_LINE_HEIGHT;
    let total = TOTAL_SIZE * TOTAL_LINE_HEIGHT + label;
    let Ok(data) = reading.summary(reading.shown_source(chosen)) else {
        return total + SECTION_GAP + 2. * label;
    };
    let mut height = total;
    let providers = [data.codex, data.claude]
        .iter()
        .filter(|days| week_total(days) > 0)
        .count();
    let known = week_total(&data.codex).saturating_add(week_total(&data.claude));
    let providers = providers + usize::from(week_total(&data.days) > known);
    if providers > 0 {
        height += SECTION_GAP
            + providers as f32 * PROVIDER_SIZE * PANEL_LINE_HEIGHT
            + (providers - 1) as f32 * ROW_GAP;
    }
    height += SECTION_GAP + CHART_HEIGHT;
    if let Some(types) = data.tokens.filter(|types| types.total() > 0) {
        let count = [types.input, types.cached, types.written, types.output]
            .iter()
            .filter(|count| **count > 0)
            .count();
        let rows = count.div_ceil(2) as f32;
        height +=
            SECTION_GAP + TYPE_BAR_HEIGHT + ROW_GAP + rows * label + (rows - 1.) * LEGEND_ROW_GAP;
    }
    if usage_note(data).is_some() {
        height += SECTION_GAP + label;
    }
    height
}

pub(super) fn usage_panel(
    s: Scale,
    view: &FeedView,
    chosen: Option<UsageSource>,
    selected_day: Option<usize>,
) -> Div {
    let theme = StatusTheme(view.style.palette);
    let reading = match view.reading() {
        Some(FeedData::Usage(reading)) => Some(reading),
        _ => None,
    };
    let (Some(scroll), Some(panel)) = (view.detail_scroll, view.close_details.as_ref()) else {
        let data = reading.and_then(|reading| reading.summary(reading.shown_source(chosen)).ok());
        let fact = data.map(|data| format!("{} today", tokens(data.days[6])));
        let graph =
            data.map(|data| usage_sparkline(s, provider_series(theme.text(), data), view.dim()));
        return summary_panel(s, view, graph, fact, div().into_any_element(), true)
            .justify_center()
            .gap_0();
    };
    let Some(reading) = reading else {
        return feed_panel(s, view, None, empty_body(s, view, false), false);
    };
    let source = reading.shown_source(chosen);
    let switch = reading
        .proxy
        .is_some()
        .then(|| source_switch(s, theme, source, view, panel));
    let content = match reading.summary(source) {
        Ok(data) => usage_details(s, theme, data, switch, selected_day, panel),
        Err(message) => status_column()
            .gap(s(SECTION_GAP))
            .child(centered_row().justify_end().children(switch))
            .child(status_text(s(LABEL_SIZE), theme.muted()).child(message)),
    };
    let body = div()
        .id("expanded-usage")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .child(content);
    feed_panel(s, view, None, body.into_any_element(), false)
}

/// Segmented control for the local and proxy totals.
fn source_switch(
    s: Scale,
    theme: StatusTheme,
    shown: UsageSource,
    view: &FeedView,
    panel: &WeakEntity<FeedPanelView>,
) -> Div {
    let options = [
        (UsageSource::Local, "usage-local", "Local"),
        (UsageSource::Proxy, "usage-proxy", "Proxy"),
    ];
    let radius = s(view.style.kind.radius.min(8.));
    centered_row()
        .flex_none()
        .gap(s(2.))
        .p(s(2.))
        .rounded(radius)
        .bg(theme.track())
        .children(options.map(|(source, id, label)| {
            let panel = panel.clone();
            panel_button(s, id, 26.)
                .aria_label(format!("{label} usage"))
                .rounded(radius)
                .text_color(theme.muted())
                .hover(move |button| button.text_color(theme.text()))
                .when(shown == source, |button| {
                    button.bg(theme.panel()).text_color(theme.text())
                })
                .on_click(move |_, _, cx| {
                    let chosen = panel.update(cx, |panel, cx| {
                        let index = panel.index;
                        panel.usage_day = None;
                        panel
                            .board
                            .update(cx, |board, cx| board.choose_usage_source(index, source, cx));
                    });
                    if let Err(error) = chosen {
                        log::debug!("usage card already closed: {error:#}");
                    }
                })
                .child(label)
        }))
}

fn usage_details(
    s: Scale,
    theme: StatusTheme,
    data: &UsageSummary,
    switch: Option<Div>,
    selected_day: Option<usize>,
    panel: &WeakEntity<FeedPanelView>,
) -> Div {
    let week = week_total(&data.days);
    let series = provider_series(theme.text(), data);
    let label = |text: String| status_text(s(LABEL_SIZE), theme.muted()).child(text);
    let total = div()
        .flex()
        .items_start()
        .justify_between()
        .child(
            status_column()
                .child(
                    div()
                        .text_size(s(TOTAL_SIZE))
                        .line_height(relative(TOTAL_LINE_HEIGHT))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tokens(week)),
                )
                .child(label(format!(
                    "Last 7 days · {} today",
                    tokens(data.days[6])
                ))),
        )
        .children(switch);
    let providers = (!series.is_empty()).then(|| {
        status_column()
            .gap(s(ROW_GAP))
            .children(series.iter().map(|series| {
                let count = week_total(&series.days);
                centered_row()
                    .gap(s(10.))
                    .text_size(s(PROVIDER_SIZE))
                    .child(status_dot(s, series.color))
                    .child(div().flex_1().min_w_0().truncate().child(series.name))
                    .child(label(percent(count, week)))
                    .child(
                        div()
                            .min_w(s(56.))
                            .flex()
                            .justify_end()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tokens(count)),
                    )
            }))
    });
    let types = data
        .tokens
        .filter(|types| types.total() > 0)
        .map(|types| token_type_bar(s, theme, types));
    status_column()
        .gap(s(SECTION_GAP))
        .child(total)
        .children(providers)
        .child(daily_chart(s, theme, series, data, selected_day, panel))
        .children(types)
        .children(usage_note(data).map(|note| label(note.to_owned())))
}

/// Segmented bar of the week by token type, with its legend in two columns.
fn token_type_bar(s: Scale, theme: StatusTheme, types: Tokens) -> Div {
    let sum = types.total().max(1) as f32;
    let types = token_types(theme, types);
    let bar = div()
        .flex()
        .gap(s(2.))
        .h(s(TYPE_BAR_HEIGHT))
        .rounded(s(TYPE_BAR_HEIGHT / 2.))
        .overflow_hidden()
        .children(types.iter().map(|(_, count, color)| {
            div()
                .h_full()
                .min_w(s(3.))
                .flex_basis(relative(*count as f32 / sum))
                .flex_shrink(1.)
                .bg(*color)
        }));
    let legend = types.chunks(2).map(|pair| {
        div().flex().gap(s(20.)).children((0..2).map(|column| {
            centered_row()
                .flex_1()
                .min_w_0()
                .gap(s(ROW_GAP))
                .text_size(s(LABEL_SIZE))
                .children(
                    pair.get(column)
                        .into_iter()
                        .flat_map(|(name, count, color)| {
                            let parts: [AnyElement; 3] = [
                                div()
                                    .flex_none()
                                    .size(s(8.))
                                    .rounded(s(2.))
                                    .bg(*color)
                                    .into_any_element(),
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(theme.muted())
                                    .child(*name)
                                    .into_any_element(),
                                div().child(tokens(*count)).into_any_element(),
                            ];
                            parts
                        }),
                )
        }))
    });
    status_column()
        .gap(s(ROW_GAP))
        .child(bar)
        .child(status_column().gap(s(LEGEND_ROW_GAP)).children(legend))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_the_proxy_while_it_answers_unless_the_user_chose() {
        let summary = UsageSummary {
            start: time::macros::date!(2026 - 12 - 19),
            days: [1; 7],
            codex: [1; 7],
            claude: [0; 7],
            tokens: None,
            incomplete: false,
        };
        let reading = |proxy| UsageReading {
            local: summary.clone(),
            proxy,
        };
        let (local, proxy) = (UsageSource::Local, UsageSource::Proxy);
        let working = reading(Some(Ok(summary.clone())));
        assert_eq!(working.shown_source(None), proxy);
        assert_eq!(working.shown_source(Some(local)), local);
        let failed = reading(Some(Err("offline")));
        assert_eq!(failed.shown_source(None), local);
        assert_eq!(
            failed.summary(failed.shown_source(Some(proxy))),
            Err("offline")
        );
        assert_eq!(reading(None).shown_source(Some(proxy)), local);
    }

    #[test]
    fn abbreviates_token_counts() {
        for (count, text) in [
            (0, "0"),
            (999, "999"),
            (1_840_000, "1.84M"),
            (11_000_000, "11M"),
            (1_500_000, "1.5M"),
            (120_000_000, "120M"),
            (12_340_000, "12.3M"),
            (456_700, "457K"),
            (999_999, "1M"),
            (999_999_999, "1B"),
        ] {
            assert_eq!(tokens(count), text);
        }
    }

    #[test]
    fn proxy_tokens_without_a_known_provider_get_their_own_series() {
        let data = |codex, claude| UsageSummary {
            start: time::macros::date!(2026 - 12 - 19),
            days: [10; 7],
            codex: [codex; 7],
            claude: [claude; 7],
            tokens: None,
            incomplete: false,
        };
        let names = |data| {
            provider_series(rgb(0xffffff).into(), &data)
                .iter()
                .map(|series| (series.name, series.days[0]))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(data(2, 5)),
            [("Claude Code", 5), ("Other", 3), ("Codex", 2)]
        );
        assert_eq!(names(data(4, 6)), [("Claude Code", 6), ("Codex", 4)]);
        assert_eq!(names(data(0, 0)), [("All models", 10)]);
    }
}
