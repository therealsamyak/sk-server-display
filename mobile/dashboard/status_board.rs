use super::{
    Dashboard, Screen,
    components::{ACCENT, MUTED, action, card, heading, meter_track, row},
};
use gpui::{prelude::*, *};

const BOARD_BACKGROUND: u32 = 0x0d1828;
const WARNING: u32 = 0xffce86;
const LAVENDER: u32 = 0xc5b3ff;

impl Dashboard {
    pub(super) fn status_board(&self, cx: &mut Context<Self>) -> Div {
        let (top, bottom, left, right) = gpui_mobile::safe_area_insets();
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(BOARD_BACKGROUND))
            .pl(px(left))
            .pr(px(right))
            .pt(px(top))
            .pb(px(bottom))
            .child(
                div()
                    .w_full()
                    .flex_none()
                    .border_b_1()
                    .border_color(rgba(0xffffff22))
                    .child(
                        row()
                            .w_full()
                            .max_w(px(552.))
                            .mx_auto()
                            .px_4()
                            .py_3()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_size(px(24.))
                                            .line_height(px(28.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("Status board"),
                                    )
                                    .child(detail("Demo data")),
                            )
                            .child(action("status-board-back", "Back").on_click(
                                cx.listener(|this, _, _, cx| this.show(Screen::Home, cx)),
                            )),
                    ),
            )
            .child(
                div()
                    .id("status-board-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .w_full()
                            .max_w(px(552.))
                            .mx_auto()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .p_4()
                            .child(overview())
                            .child(fleet())
                            .child(agent_usage()),
                    ),
            )
    }
}

fn overview() -> Div {
    card()
        .gap_3()
        .child(heading("Overview"))
        .child(health_row("Hosts", "5 / 6 online", "1 offline"))
        .child(health_row(
            "Containers",
            "18 / 20 running",
            "1 restarting · 1 stopped",
        ))
        .child(health_row("Services", "8 / 9 healthy", "1 degraded"))
}

fn health_row(label: &'static str, total: &'static str, issue: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .border_t_1()
        .border_color(rgba(0xffffff22))
        .pt_2()
        .child(
            row().child(label).child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(ACCENT))
                    .child(total),
            ),
        )
        .child(
            div()
                .text_size(px(13.))
                .text_color(rgb(WARNING))
                .child(issue),
        )
}

fn fleet() -> Div {
    card()
        .gap_3()
        .child(heading("Fleet resources"))
        .child(resource("CPU", "42%", 0.42, ACCENT))
        .child(resource("RAM", "61%", 0.61, ACCENT))
        .child(resource("Storage", "62% · 1.24 / 2.00 TB", 0.62, LAVENDER))
        .child(health_row("Disks", "3 / 4 healthy", "1 needs attention"))
}

fn resource(label: &'static str, value: &'static str, ratio: f32, color: u32) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(row().child(label).child(detail(value)))
        .child(meter_track(ratio, color))
}

fn agent_usage() -> Div {
    card()
        .gap_3()
        .child(heading("Coding-agent usage"))
        .child(
            row()
                .items_start()
                .child(token_total("1.84M", "Tokens today"))
                .child(token_total("8.72M", "Tokens in the last 7 days")),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .border_t_1()
                .border_color(rgba(0xffffff22))
                .pt_3()
                .child(row().child("Codex today").child(detail("1.22M")))
                .child(row().child("Claude today").child(detail("620K")))
                .child(resource("Cached today", "68%", 0.68, LAVENDER)),
        )
}

fn token_total(value: &'static str, label: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_size(px(24.))
                .line_height(px(28.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(ACCENT))
                .child(value),
        )
        .child(detail(label))
}

fn detail(label: &'static str) -> Div {
    div().text_size(px(13.)).text_color(rgb(MUTED)).child(label)
}
