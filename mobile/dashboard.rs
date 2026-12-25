mod components;
mod portrait_images;
mod status_board;
mod wallpapers;

use crate::{
    reading,
    status_format::{format_status_clock, format_status_date},
};
use components::{action, metrics, row};
use gpui::{prelude::*, *};
use portrait_images::PortraitImages;
use std::{path::PathBuf, time::Duration};
use time::{OffsetDateTime, UtcOffset};
use wallpapers::Wallpapers;

struct Dashboard {
    focus: FocusHandle,
    wallpapers: Wallpapers,
    images: PortraitImages,
    screen: Screen,
}

#[derive(PartialEq, Eq)]
enum Screen {
    Home,
    Wallpapers,
    StatusBoard,
}

impl Dashboard {
    fn new(files: PathBuf, cx: &mut Context<Self>) -> Self {
        #[cfg(target_os = "android")]
        crate::android::CAN_GO_BACK.store(false, std::sync::atomic::Ordering::Relaxed);
        let wallpapers = Wallpapers::load(files);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                if this
                    .update(cx, |this, cx| {
                        if this.screen != Screen::Wallpapers && this.wallpapers.rotation_due() {
                            this.wallpapers.advance();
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
            wallpapers,
            images: PortraitImages::default(),
            screen: Screen::Home,
        }
    }

    fn show(&mut self, screen: Screen, cx: &mut Context<Self>) {
        #[cfg(target_os = "android")]
        crate::android::CAN_GO_BACK
            .store(screen != Screen::Home, std::sync::atomic::Ordering::Relaxed);
        self.screen = screen;
        cx.notify();
    }
}

impl Render for Dashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div()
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
            .line_height(px(20.));
        let screen = div()
            .id("screen")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.screen != Screen::Home && event.keystroke.key == "escape" {
                    this.show(Screen::Home, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .relative()
            .size_full();
        if self.screen == Screen::StatusBoard {
            return root.child(screen.child(self.status_board(cx)));
        }
        self.request_portraits(self.screen == Screen::Wallpapers, window, cx);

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
        if self.screen == Screen::Wallpapers {
            bottom = bottom.child(self.gallery(cx));
        } else {
            bottom = bottom
                .child(
                    action("open-status-board", "Status board")
                        .on_click(cx.listener(|this, _, _, cx| this.show(Screen::StatusBoard, cx))),
                )
                .child(metrics(data))
                .child(
                    row()
                        .child(action("wallpapers", "Wallpapers").on_click(
                            cx.listener(|this, _, _, cx| this.show(Screen::Wallpapers, cx)),
                        ))
                        .when(self.wallpapers.portraits.len() > 1, |row| {
                            row.child(action("next", "Next").on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.wallpapers.advance();
                                    cx.notify();
                                },
                            )))
                        }),
                );
        }
        if self.wallpapers.save_failed {
            bottom = bottom.child("Could not save wallpaper preferences.");
        }
        content = content.child(bottom);
        root.when_some(
            self.images
                .background()
                .filter(|_| !self.wallpapers.portraits.is_empty()),
            |root, image| {
                root.child(
                    img(image)
                        .absolute()
                        .size_full()
                        .object_fit(ObjectFit::Cover),
                )
            },
        )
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
        .child(screen.overflow_y_scroll().child(content))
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
        report_error(format!("Could not open GPUI window: {error}"));
    }
}

fn report_error(message: String) {
    #[cfg(target_os = "android")]
    log::error!("{message}");
    #[cfg(not(target_os = "android"))]
    eprintln!("{message}");
}
