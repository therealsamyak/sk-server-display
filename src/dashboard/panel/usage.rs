//! Coding agent usage card: a small graph, or a compact version of the usage
//! page of T3 Code when expanded.

use gpui::{AnyElement, Div, FontWeight, Hsla, WeakEntity, div, prelude::*, relative, rgb};

use super::frame::{feed_panel, status_dot, summary_panel};
use super::{FeedPanelView, FeedView, PANEL_LINE_HEIGHT};
use crate::dashboard::elements::{centered_row, panel_button, status_column, status_text};
use crate::dashboard::theme::{Scale, StatusTheme};
use crate::metrics::FeedData;
use crate::metrics::agent_usage::{Tokens, UsageRange, UsageReading, UsageSummary, range_total};
use chart::{CHART_HEIGHT, MIN_CHART_HEIGHT, Series, daily_chart, usage_sparkline};

mod chart;

const CLAUDE_COLOR: u32 = 0xd97757;
const OTHER_COLOR: u32 = 0x5b9bbd;

const SECTION_GAP: f32 = 5.;
const RANGE_BUTTON_HEIGHT: f32 = 22.;
const RANGE_PADDING: f32 = 2.;
const TOTAL_SIZE: f32 = 22.;
const TOTAL_LINE_HEIGHT: f32 = 1.1;
const LABEL_SIZE: f32 = 12.;
const LEGEND_SIZE: f32 = 11.;
const ROW_GAP: f32 = 6.;
const TYPE_BAR_HEIGHT: f32 = 6.;
const TYPE_BAR_GAP: f32 = 4.;
const LEGEND_ROW_GAP: f32 = 3.;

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
    let mut other = data.days.clone();
    for ((other, codex), claude) in other.iter_mut().zip(&data.codex).zip(&data.claude) {
        *other = other.saturating_sub(codex.saturating_add(*claude));
    }
    let known = range_total(&data.codex) > 0 || range_total(&data.claude) > 0;
    let other_name = if known { "Other" } else { "All models" };
    let mut series: Vec<Series> = [
        ("Codex", codex, data.codex.clone()),
        ("Claude Code", rgb(CLAUDE_COLOR).into(), data.claude.clone()),
        (other_name, rgb(OTHER_COLOR).into(), other),
    ]
    .into_iter()
    .map(|(name, color, days)| Series { name, color, days })
    .filter(|series| range_total(&series.days) > 0)
    .collect();
    series.sort_by_key(|series| std::cmp::Reverse(range_total(&series.days)));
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

fn usage_note(reading: &UsageReading) -> Option<&'static str> {
    let data = reading.summary().ok()?;
    if matches!(reading, UsageReading::Local(_)) && data.incomplete {
        Some("Some local session records could not be verified.")
    } else if range_total(&data.days) == 0 {
        Some("No usage in this range")
    } else {
        None
    }
}

// Reserve the provider and breakdown rows across ranges. The plot absorbs height changes.
const PROVIDERS_HEIGHT: f32 = 2. * LABEL_SIZE * PANEL_LINE_HEIGHT;
const BREAKDOWN_HEIGHT: f32 =
    TYPE_BAR_HEIGHT + TYPE_BAR_GAP + 2. * LEGEND_SIZE * PANEL_LINE_HEIGHT + LEGEND_ROW_GAP;
const DETAIL_WITHOUT_CHART: f32 = RANGE_BUTTON_HEIGHT
    + 2. * RANGE_PADDING
    + 4. * SECTION_GAP
    + TOTAL_SIZE * TOTAL_LINE_HEIGHT
    + PROVIDERS_HEIGHT
    + BREAKDOWN_HEIGHT;
pub(super) const USAGE_DETAIL_HEIGHT: f32 = DETAIL_WITHOUT_CHART + CHART_HEIGHT;

pub(super) fn usage_panel(
    s: Scale,
    view: &FeedView,
    range: UsageRange,
    selected_day: Option<usize>,
) -> Div {
    let theme = StatusTheme(view.style.palette);
    let reading = match view.reading() {
        Some(FeedData::Usage(reading)) => Some(reading),
        _ => None,
    };
    let (Some(scroll), Some(panel)) = (view.detail_scroll, view.close_details.as_ref()) else {
        let data = reading.and_then(|reading| reading.summary().ok());
        let fact = Some(data.map_or_else(
            || format!("Unavailable · {}", range.label()),
            |data| {
                let total = tokens(range_total(&data.days));
                if data.hourly_start.is_some() {
                    format!("{total} · Past 24h")
                } else {
                    format!("{total} · {} days", data.days.len())
                }
            },
        ));
        let graph =
            data.map(|data| usage_sparkline(s, provider_series(theme.text(), data), view.dim()));
        return summary_panel(s, view, graph, fact, div().into_any_element(), true)
            .justify_center()
            .gap_0();
    };
    let switch = centered_row()
        .flex_none()
        .gap(s(2.))
        .p(s(RANGE_PADDING))
        .rounded(s(8.))
        .bg(theme.track())
        .children(UsageRange::ALL.map(|choice| {
            let panel = panel.clone();
            panel_button(s, choice.label(), RANGE_BUTTON_HEIGHT)
                .rounded(s(6.))
                .aria_label(choice.label())
                .text_color(theme.muted())
                .hover(move |button| button.text_color(theme.text()))
                .when(choice == range, |button| {
                    button.bg(theme.panel()).text_color(theme.text())
                })
                .on_click(move |_, _, cx| {
                    let _ = panel.update(cx, |panel, cx| {
                        panel.usage_day = None;
                        panel.board.update(cx, |board, cx| {
                            board.choose_usage_range(panel.index, choice, cx)
                        });
                    });
                })
                .child(choice.label())
        }));
    let content = match reading {
        Some(reading) => match reading.summary() {
            Ok(data) => usage_details(s, theme, data, usage_note(reading), selected_day, panel),
            Err(message) => {
                status_column().child(status_text(s(LABEL_SIZE), theme.muted()).child(message))
            }
        },
        None => {
            status_column().child(status_text(s(LABEL_SIZE), theme.muted()).child("Loading usage…"))
        }
    };
    let body = div()
        .id("expanded-usage")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .child(
            status_column()
                .h_full()
                .min_h(s(DETAIL_WITHOUT_CHART + MIN_CHART_HEIGHT))
                .gap(s(SECTION_GAP))
                .child(centered_row().flex_none().child(switch))
                .child(content),
        );
    feed_panel(s, view, None, body.into_any_element(), false)
}

fn usage_details(
    s: Scale,
    theme: StatusTheme,
    data: &UsageSummary,
    note: Option<&'static str>,
    selected_day: Option<usize>,
    panel: &WeakEntity<FeedPanelView>,
) -> Div {
    let total_tokens = range_total(&data.days);
    let series = provider_series(theme.text(), data);
    let label = |text: String| status_text(s(LABEL_SIZE), theme.muted()).child(text);
    let caption = if data.hourly_start.is_some() {
        "Past 24 hours".to_string()
    } else {
        format!(
            "Last {} days · {} today",
            data.days.len(),
            tokens(*data.days.last().unwrap())
        )
    };
    let total = div()
        .flex()
        .flex_none()
        .items_baseline()
        .justify_between()
        .gap(s(ROW_GAP))
        .child(
            div()
                .flex_none()
                .text_size(s(TOTAL_SIZE))
                .line_height(relative(TOTAL_LINE_HEIGHT))
                .font_weight(FontWeight::SEMIBOLD)
                .child(tokens(total_tokens)),
        )
        .child(label(caption).min_w_0().truncate());
    let providers = centered_row()
        .h(s(PROVIDERS_HEIGHT))
        .flex_none()
        .gap(s(ROW_GAP))
        .children(series.iter().map(|series| {
            let count = range_total(&series.days);
            status_column()
                .flex_1()
                .min_w_0()
                .text_size(s(LABEL_SIZE))
                .child(
                    centered_row()
                        .gap(s(ROW_GAP))
                        .child(status_dot(s, series.color))
                        .child(div().min_w_0().truncate().child(series.name)),
                )
                .child(
                    centered_row()
                        .gap(s(ROW_GAP))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(tokens(count)))
                        .child(label(percent(count, total_tokens)).min_w_0().truncate()),
                )
        }));
    let types = data
        .tokens
        .filter(|types| types.total() > 0)
        .map(|types| token_type_bar(s, theme, types));
    status_column()
        .flex_1()
        .min_h_0()
        .gap(s(SECTION_GAP))
        .child(total)
        .child(providers)
        .child(daily_chart(s, theme, series, data, selected_day, panel))
        .child(
            status_column()
                .min_h(s(BREAKDOWN_HEIGHT))
                .flex_none()
                .children(types)
                .children(note.map(|note| label(note.to_owned()))),
        )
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
        div().flex().gap(s(12.)).children((0..2).map(|column| {
            centered_row()
                .flex_1()
                .min_w_0()
                .gap(s(ROW_GAP))
                .text_size(s(LEGEND_SIZE))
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
        .gap(s(TYPE_BAR_GAP))
        .child(bar)
        .child(status_column().gap(s(LEGEND_ROW_GAP)).children(legend))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_read_errors_warn_about_unreadable_sessions() {
        let summary = UsageSummary {
            hourly_start: None,
            history: crate::metrics::agent_usage::UsageHistory::Local,
            start: time::macros::date!(2026 - 12 - 19),
            days: vec![1; 7],
            codex: vec![1; 7],
            claude: vec![0; 7],
            tokens: None,
            incomplete: true,
        };
        assert!(usage_note(&UsageReading::Local(summary.clone())).is_some());
        assert_eq!(usage_note(&UsageReading::Proxy(Ok(summary))), None);
        let failed = UsageReading::Proxy(Err("offline"));
        assert!(!failed.is_empty());
        assert_eq!(failed.summary(), Err("offline"));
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
            hourly_start: None,
            history: crate::metrics::agent_usage::UsageHistory::Local,
            start: time::macros::date!(2026 - 12 - 19),
            days: vec![10; 7],
            codex: vec![codex; 7],
            claude: vec![claude; 7],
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
