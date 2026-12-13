use crate::{Reading, reading};
use crate::{
    shared::{slide_order::adjacent_slide, usage},
    status_format::*,
};
use gpui::{prelude::*, *};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};
use time::{OffsetDateTime, UtcOffset};

const ACCENT: u32 = 0x92e4ff;
const MUTED: u32 = 0xb9cadd;
const ROTATION: Duration = Duration::from_secs(15 * 60);

struct Dashboard {
    focus: FocusHandle,
    files: PathBuf,
    portraits: Vec<PathBuf>,
    current: usize,
    settings: bool,
    rotate: bool,
    changed: Instant,
    save_failed: bool,
}

impl Dashboard {
    fn new(files: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut portraits: Vec<_> = fs::read_dir(files.join("portraits"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "jpg"))
            .collect();
        portraits.sort();
        let saved = fs::read_to_string(files.join("display")).unwrap_or_default();
        let mut lines = saved.lines();
        let current = lines
            .next()
            .and_then(|name| {
                portraits
                    .iter()
                    .position(|p| p.file_name().is_some_and(|f| f == name))
            })
            .unwrap_or(0);
        let rotate = lines.next() == Some("rotate") && portraits.len() > 1;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                if this
                    .update(cx, |this, cx| {
                        if this.rotate && !this.settings && this.changed.elapsed() >= ROTATION {
                            this.advance();
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        })
        .detach();
        Self {
            focus: cx.focus_handle(),
            files,
            portraits,
            current,
            settings: false,
            rotate,
            changed: Instant::now(),
            save_failed: false,
        }
    }

    fn save(&mut self) {
        self.changed = Instant::now();
        if let Some(name) = self
            .portraits
            .get(self.current)
            .and_then(|path| path.file_name())
        {
            let mode = if self.rotate { "rotate" } else { "fixed" };
            let temp = self.files.join("display.tmp");
            self.save_failed = fs::write(&temp, format!("{}\n{mode}", name.to_string_lossy()))
                .and_then(|_| fs::rename(temp, self.files.join("display")))
                .is_err();
        }
    }

    fn advance(&mut self) {
        if let Some(next) = adjacent_slide(self.portraits.len(), Some(self.current), true, |i| {
            self.portraits[i].is_file()
        }) {
            self.current = next;
            self.save();
        }
    }

    fn gallery(&self, cx: &mut Context<Self>) -> Div {
        let mut panel = card()
            .gap_3()
            .child(row().child(heading("Mobile wallpapers")).child(
                action("done", "Done").on_click(cx.listener(|this, _, _, cx| {
                    this.settings = false;
                    cx.notify();
                })),
            ));
        if self.portraits.is_empty() {
            return panel.child("No portraits installed. Using the solid background.");
        }
        let current = self.current;
        panel = panel.child(
            div()
                .id("gallery")
                .overflow_x_scroll()
                .flex()
                .gap_2()
                .children(self.portraits.iter().enumerate().map(|(i, path)| {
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
                        .flex_1()
                        .p_1()
                        .rounded_lg()
                        .border_2()
                        .border_color(rgb(if i == current { ACCENT } else { 0x344256 }))
                        .child(
                            img(path.clone())
                                .w_full()
                                .h(px(112.))
                                .object_fit(ObjectFit::Cover),
                        )
                        .child(div().text_size(px(12.)).truncate().child(name))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.current = i;
                            this.save();
                            cx.notify();
                        }))
                })),
        );
        if self.portraits.len() > 1 {
            panel = panel.child(
                row().child("Rotate every 15 min").child(
                    action("rotate", if self.rotate { "On" } else { "Off" })
                        .aria_selected(self.rotate)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.rotate = !this.rotate;
                            this.save();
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

    fn metrics(&self, data: Reading) -> Div {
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
}

fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .rounded_xl()
        .p_4()
        .border_1()
        .border_color(rgba(0xffffff33))
        .bg(rgba(0x091424ec))
}
fn heading(label: &'static str) -> Div {
    div()
        .text_size(px(17.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}
fn row() -> Div {
    div().flex().items_center().justify_between().gap_2()
}
fn action(id: &'static str, label: &'static str) -> Stateful<Div> {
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
        .child(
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
                ),
        )
}

impl Render for Dashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(target_os = "android")]
        crate::android::GALLERY.store(self.settings, std::sync::atomic::Ordering::Relaxed);
        let data = reading();
        let at = OffsetDateTime::now_utc();
        let offset = UtcOffset::from_whole_seconds(data.offset).unwrap_or(UtcOffset::UTC);
        let size = window.viewport_size();
        let short = size.height < px(560.);
        let clock = if short { 52. } else { 78. };
        let (top, bottom, left, right) = gpui_mobile::safe_area_insets();
        let mut content = div()
            .flex()
            .flex_col()
            .min_h_full()
            .pt(px(20. + top))
            .pb(px(20. + bottom))
            .pl(px(16. + left))
            .pr(px(16. + right))
            .justify_between()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(clock))
                            .line_height(px(clock + 8.))
                            .font_weight(FontWeight::LIGHT)
                            .child(format_status_clock(at, offset)),
                    )
                    .child(
                        div()
                            .text_size(px(16.))
                            .child(format_status_date(at, offset).replace(" | ", ", ")),
                    ),
            );
        let mut bottom = div().flex().flex_col().gap_3().w_full().max_w(px(520.));
        if self.settings {
            bottom = bottom.child(self.gallery(cx));
        } else {
            bottom = bottom.child(self.metrics(data)).child(
                row()
                    .child(action("wallpapers", "Wallpapers").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.settings = true;
                            cx.notify();
                        },
                    )))
                    .when(self.portraits.len() > 1, |row| {
                        row.child(
                            action("next", "Next").on_click(cx.listener(|this, _, _, cx| {
                                this.advance();
                                cx.notify();
                            })),
                        )
                    }),
            );
        }
        if self.save_failed {
            bottom = bottom.child("Could not save wallpaper preferences.");
        }
        content = content.child(bottom);
        div()
            .size_full()
            .relative()
            .bg(rgb(0x12223a))
            .text_color(rgb(0xf5f9ff))
            .font_family(if cfg!(target_os = "ios") {
                ".AppleSystemUIFont"
            } else {
                "Roboto"
            })
            .text_size(px(14.))
            .line_height(px(20.))
            .when_some(self.portraits.get(self.current), |root, path| {
                root.child(
                    img(path.clone())
                        .absolute()
                        .size_full()
                        .object_fit(ObjectFit::Cover),
                )
            })
            .child(div().absolute().inset_0().bg(rgba(0x04091842)))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .w_full()
                    .h(px(182.))
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(rgba(0x050a19ba), 0.),
                        linear_color_stop(rgba(0x050a1900), 1.),
                    )),
            )
            .child(
                div()
                    .id("screen")
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        if this.settings && event.keystroke.key == "escape" {
                            this.settings = false;
                            window.prevent_default();
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .relative()
                    .size_full()
                    .overflow_y_scroll()
                    .child(content),
            )
    }
}

pub fn launch(cx: &mut App, files: PathBuf) {
    if let Err(error) = cx.open_window(WindowOptions::default(), |window, cx| {
        cx.new(|cx| {
            let dashboard = Dashboard::new(files, cx);
            window.focus(&dashboard.focus, cx);
            dashboard
        })
    }) {
        eprintln!("Could not open GPUI window: {error}");
    }
}
