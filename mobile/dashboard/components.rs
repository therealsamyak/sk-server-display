use super::{Dashboard, Screen};
use crate::{
    Reading,
    shared::usage,
    status_format::{format_status_uptime, format_status_usage, status_percent_text},
};
use gpui::{prelude::*, *};

pub(super) const ACCENT: u32 = 0x92e4ff;
pub(super) const MUTED: u32 = 0xb9cadd;

impl Dashboard {
    pub(super) fn gallery(&self, cx: &mut Context<Self>) -> Div {
        let mut panel = card().gap_3().child(
            row().child(heading("Mobile wallpapers")).child(
                action("done", "Done")
                    .on_click(cx.listener(|this, _, _, cx| this.show(Screen::Home, cx))),
            ),
        );
        let portraits = &self.wallpapers.portraits;
        if portraits.is_empty() {
            return panel.child("No portraits installed. Using the solid background.");
        }
        let current = self.wallpapers.current;
        panel = panel.child(
            div()
                .id("gallery")
                .overflow_x_scroll()
                .flex()
                .gap_2()
                .children(portraits.iter().enumerate().map(|(i, path)| {
                    let name = path
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .replace('-', " ");
                    div()
                        .id(("portrait", i))
                        .role(Role::Button)
                        .aria_label(name.clone())
                        .aria_selected(i == current)
                        .min_w(px(58.))
                        .max_w(px(140.))
                        .flex_1()
                        .p_1()
                        .rounded_lg()
                        .border_2()
                        .border_color(rgb(if i == current { ACCENT } else { 0x344256 }))
                        .child(
                            div()
                                .w_full()
                                .h(px(112.))
                                .rounded_md()
                                .bg(rgb(0x1b2a40))
                                .when_some(self.images.thumbnail(path), |frame, image| {
                                    frame.child(img(image).size_full().object_fit(ObjectFit::Cover))
                                }),
                        )
                        .child(div().text_size(px(12.)).truncate().child(name))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.wallpapers.select(i);
                            cx.notify();
                        }))
                })),
        );
        if portraits.len() > 1 {
            panel = panel.child(
                row().child("Rotate every 15 min").child(
                    action("rotate", if self.wallpapers.rotate { "On" } else { "Off" })
                        .aria_selected(self.wallpapers.rotate)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.wallpapers.toggle_rotation();
                            cx.notify();
                        })),
                ),
            );
        }
        panel.child(
            div()
                .text_size(px(12.))
                .text_color(rgb(MUTED))
                .child(concat!(
                    "Server Status Display  ·  ",
                    env!("CARGO_PKG_VERSION")
                )),
        )
    }
}

pub(super) fn metrics(data: Reading) -> Div {
    let battery = if (0..=100).contains(&data.battery) {
        format!(
            "{}{}",
            status_percent_text(Some(data.battery as f32)),
            if data.charging { "  ·  Charging" } else { "" }
        )
    } else {
        "Unavailable".into()
    };
    card()
        .gap_3()
        .child(
            row()
                .child(heading("This phone"))
                .child(div().text_color(rgb(ACCENT)).child(battery)),
        )
        .child(meter("Memory", data.memory, ACCENT))
        .child(meter("Storage", data.disk, 0xc5b3ff))
        .when_some(data.uptime, |card, seconds| {
            card.child(
                row()
                    .text_color(rgb(MUTED))
                    .child("Uptime")
                    .child(format_status_uptime(seconds)),
            )
        })
}

pub(super) fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .rounded_xl()
        .p_4()
        .border_1()
        .border_color(rgba(0xffffff33))
        .bg(rgba(0x091424ec))
}

pub(super) fn heading(label: &'static str) -> Div {
    div()
        .text_size(px(17.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

pub(super) fn row() -> Div {
    div().flex().items_center().justify_between().gap_2()
}

pub(super) fn action(id: &'static str, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .flex()
        .items_center()
        .justify_center()
        .h(px(48.))
        .min_w(px(56.))
        .px_3()
        .rounded_lg()
        .bg(rgba(0x152840ef))
        .border_1()
        .border_color(rgba(0xffffff40))
        .text_color(rgb(ACCENT))
        .child(label)
}

fn meter(label: &'static str, pair: (i64, i64), color: u32) -> Div {
    let (used, total, ratio) = usage(pair.0, pair.1);
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            row()
                .child(label)
                .child(div().text_color(rgb(MUTED)).child(if total == 0 {
                    "Unavailable".to_string()
                } else {
                    format_status_usage(used, total)
                })),
        )
        .child(meter_track(ratio, color))
}

pub(super) fn meter_track(ratio: f32, color: u32) -> Div {
    div()
        .w_full()
        .h(px(5.))
        .rounded_full()
        .bg(rgb(0x303c51))
        .child(
            div()
                .w(relative(ratio))
                .h_full()
                .rounded_full()
                .bg(rgb(color)),
        )
}
