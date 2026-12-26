//! On-demand usage from local sessions or a configured proxy.
use std::time::Duration;

use gpui::{
    Context, Div, FontWeight, Role, Task, Window, div, prelude::*, px, relative, rgb, rgba,
};

use super::{StatusView, ToggleAgentUsage};
use crate::{
    fonts::{STATUS_MONO_FONT_FAMILY, STATUS_SANS_FONT_FAMILY},
    metrics::agent_usage::{UsageProxy, UsageReader, UsageReport},
};

const CYAN: u32 = 0x75e2d1;
const VIOLET: u32 = 0xc4adff;
const MUTED: u32 = 0xa4b6ca;
const LINE: u32 = 0x2e3c50;

pub(super) struct AgentPanel {
    report: Option<Result<UsageReport, &'static str>>,
    source: UsageSource,
    compact: bool,
    _poll: Task<()>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UsageSource {
    Local,
    Proxy,
}

impl UsageSource {
    fn label(self) -> &'static str {
        match self {
            Self::Local => "Local sessions",
            Self::Proxy => "Proxy usage",
        }
    }
}

impl StatusView {
    pub(super) fn agent_usage_available(&self) -> bool {
        self.picker.is_none() && self.update_dialog.is_none()
    }

    pub(super) fn agents_expanded(&self) -> bool {
        self.agents.as_ref().is_some_and(|panel| !panel.compact)
    }

    pub(super) fn toggle_usage_pin(
        &mut self,
        _: &super::ToggleUsagePin,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.agent_usage_available()
            && let Some(panel) = &mut self.agents
        {
            panel.compact = !panel.compact;
            cx.notify();
        }
    }

    pub(super) fn toggle_agent_usage(
        &mut self,
        _: &ToggleAgentUsage,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.agent_usage_available() {
            return;
        }
        if self.agents.take().is_none() {
            self.show_usage(UsageSource::Local, cx);
        }
        cx.notify();
    }

    fn show_usage(&mut self, source: UsageSource, cx: &mut Context<Self>) {
        let proxy = match source {
            UsageSource::Local => None,
            UsageSource::Proxy => {
                let Some(config) = self.settings.usage_proxy.clone() else {
                    return;
                };
                Some(UsageProxy::new(config))
            }
        };
        let poll = cx.spawn(async move |view, cx| {
            let mut reader = UsageReader::default();
            let mut proxy = proxy;
            loop {
                let (next_reader, next_proxy, report) = cx
                    .background_spawn(async move {
                        let report = match &proxy {
                            Some(proxy) => proxy.read(),
                            None => Ok(reader.read().into()),
                        };
                        (reader, proxy, report)
                    })
                    .await;
                reader = next_reader;
                proxy = next_proxy;
                if view
                    .update(cx, |view, cx| {
                        if let Some(panel) = &mut view.agents
                            && panel.source == source
                        {
                            panel.report = Some(report);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    return;
                }
                cx.background_executor()
                    .timer(Duration::from_secs(60))
                    .await;
            }
        });
        self.agents = Some(AgentPanel {
            report: None,
            source,
            compact: false,
            _poll: poll,
        });
        cx.notify();
    }
}

fn tokens(count: u64) -> String {
    for (unit, suffix) in [(1_000_000_000, "B"), (1_000_000, "M"), (1_000, "K")] {
        if count >= unit - unit / 200_000 {
            return format!("{:.2}{suffix}", count as f64 / unit as f64);
        }
    }
    count.to_string()
}

fn row() -> Div {
    div().flex().items_center().justify_between().gap_2()
}

fn label(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .text_size(px(13.))
        .text_color(rgb(MUTED))
        .child(text.into())
}

fn value(count: u64, size: f32) -> Div {
    div()
        .font_family(STATUS_MONO_FONT_FAMILY)
        .text_size(px(size))
        .font_weight(FontWeight::SEMIBOLD)
        .child(tokens(count))
}

fn chart(days: &[u64; 7], compact: bool, start: time::Date) -> Div {
    let peak = days.iter().copied().fold(1, u64::max) as f32;
    let height = if compact { 40. } else { 110. };
    div()
        .flex()
        .items_end()
        .gap_2()
        .children(days.iter().enumerate().map(|(i, &count)| {
            let day = start + time::Duration::days(i as i64);
            let name = if i == 6 {
                "Today".to_owned()
            } else {
                day.weekday().to_string()[..3].to_owned()
            };
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_2()
                .items_center()
                .when(!compact, |bar| bar.child(label(tokens(count))))
                .child(
                    div()
                        .w_full()
                        .h(px((height * count as f32 / peak).max(2.)))
                        .rounded_sm()
                        .bg(rgb(if count == 0 {
                            LINE
                        } else if i == 6 {
                            CYAN
                        } else {
                            0x456581
                        })),
                )
                .child(label(name))
        }))
}

impl AgentPanel {
    pub(super) fn render(&self, proxy_configured: bool, cx: &Context<StatusView>) -> Div {
        let compact = self.compact;
        let button = |id: &'static str, text: &'static str| {
            div()
                .id(id)
                .role(Role::Button)
                .aria_label(text)
                .cursor_pointer()
                .rounded_md()
                .bg(rgb(0x243345))
                .hover(|b| b.bg(rgb(0x334c66)))
                .px_3()
                .py_2()
                .text_size(px(14.))
                .child(text)
        };
        let header = row()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(19.))
                    .child("Agent usage"),
            )
            .child(
                row()
                    .child(
                        button("usage-mode", if compact { "Expand" } else { "Pin" }).on_click(
                            cx.listener(|view, _, window, cx| {
                                view.toggle_usage_pin(&super::ToggleUsagePin, window, cx);
                            }),
                        ),
                    )
                    .child(button("usage-close", "Close").on_click(cx.listener(
                        |view, _, _, cx| {
                            view.agents = None;
                            cx.notify();
                        },
                    ))),
            );
        let mut panel = div()
            .id("agent-usage")
            .occlude()
            .flex()
            .flex_col()
            .gap_4()
            .w_full()
            .max_w(px(if compact { 350. } else { 620. }))
            .max_h_full()
            .overflow_y_scroll()
            .font_family(STATUS_SANS_FONT_FAMILY)
            .text_color(rgb(0xf2f6fc))
            .bg(rgb(0x101b28))
            .rounded_xl()
            .border_1()
            .border_color(rgb(LINE))
            .p(px(if compact { 16. } else { 26. }))
            .child(header)
            .when(proxy_configured, |panel| {
                if compact {
                    return panel.child(label(self.source.label()));
                }
                panel.child(
                    div().flex().gap_2().children(
                        [
                            (UsageSource::Local, "usage-local"),
                            (UsageSource::Proxy, "usage-proxy"),
                        ]
                        .map(|(source, id)| {
                            let selected = self.source == source;
                            button(id, source.label())
                                .when(selected, |style| style.bg(rgb(0x334c66)))
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    if !selected {
                                        view.show_usage(source, cx);
                                    }
                                }))
                        }),
                    ),
                )
            });
        if let Some(Ok(report)) = &self.report {
            let data = &report.summary;
            let size = if compact { 22. } else { 36. };
            panel = panel
                .child(
                    row()
                        .child(
                            div()
                                .child(label("Tokens today"))
                                .child(value(data.today, size)),
                        )
                        .child(
                            div()
                                .child(label("Last 7 days"))
                                .child(value(data.week, size)),
                        ),
                )
                .child(chart(&data.days, compact, data.start))
                .when(report.has_provider_totals, |panel| {
                    panel
                        .child(
                            div()
                                .flex()
                                .h(px(6.))
                                .rounded_full()
                                .overflow_hidden()
                                .bg(rgb(LINE))
                                .children([(data.codex, CYAN), (data.claude, VIOLET)].map(
                                    |(count, color)| {
                                        div()
                                            .h_full()
                                            .bg(rgb(color))
                                            .w(relative(count as f32 / data.today.max(1) as f32))
                                    },
                                )),
                        )
                        .child(
                            row()
                                .child(
                                    div()
                                        .text_color(rgb(CYAN))
                                        .child(format!("Codex  {}", tokens(data.codex))),
                                )
                                .child(
                                    div()
                                        .text_color(rgb(VIOLET))
                                        .child(format!("Claude  {}", tokens(data.claude))),
                                ),
                        )
                });
            if data.incomplete {
                panel = panel.child(label("Partial data · Some usage records could not be read"));
            } else if data.week == 0 {
                panel = panel.child(label("No usage found in the last seven days"));
            }
            if !compact {
                panel = panel.child(
                    row()
                        .when(report.has_cached_total, |footer| {
                            footer.child(label(format!("Cached today  {}", tokens(data.cached))))
                        })
                        .child(label("Updates every minute")),
                );
            }
        } else if let Some(Err(message)) = &self.report {
            panel = panel.child(label(*message));
        } else {
            panel = panel.child(label("Reading usage…"));
        }
        div()
            .absolute()
            .flex()
            .justify_center()
            .when(compact, |root| {
                root.right(px(20.))
                    .bottom(px(20.))
                    .w(px(350.))
                    .max_w_full()
                    .max_h(relative(0.85))
            })
            .when(!compact, |root| {
                root.inset_0()
                    .occlude()
                    .items_center()
                    .p_4()
                    .bg(rgba(0x02081591))
            })
            .child(panel)
    }
}

#[cfg(test)]
mod tests {
    use super::tokens;
    #[test]
    fn abbreviates_token_counts() {
        assert_eq!(tokens(0), "0");
        assert_eq!(tokens(999_999), "1.00M");
        assert_eq!(tokens(999_999_999), "1.00B");
        assert_eq!(tokens(999), "999");
        assert_eq!(tokens(1_840_000), "1.84M");
        assert_eq!(tokens(2_000_000_000), "2.00B");
    }
}
