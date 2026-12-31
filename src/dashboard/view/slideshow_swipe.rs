//! Drags on the dashboard: horizontal slideshow gestures with their timed
//! transitions, and vertical scrolling of card stacks.

use std::{
    cell::Cell,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    AppContext as _, ClickEvent, Context, Div, Entity, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ObjectFit, Pixels, Point, RenderImage, ScrollHandle, StyledImage as _, Window,
    div, img, point, prelude::*, px,
};
use time::OffsetDateTime;

use super::{StatusView, layout::PagePanels};
use crate::{
    dashboard::{
        panel::FeedPanelView,
        theme::{StatusLayout, StatusTheme},
    },
    metrics::FeedId,
    wallpaper::WallpaperId,
};

/// Pointer movement required to classify a press as a drag.
const SWIPE_SLOP: Pixels = px(12.);
/// Time for a released slide to reach its edge.
const SWIPE_SETTLE_TIME: Duration = Duration::from_millis(220);
/// Time for a slide that the timer starts. No finger moves it, so it is slow enough to see.
const AUTOMATIC_SLIDE_TIME: Duration = Duration::from_millis(700);

/// Time for a slide to settle after a gesture or after the timer starts it.
fn slide_settle_time(automatic: bool) -> Duration {
    if automatic {
        AUTOMATIC_SLIDE_TIME
    } else {
        SWIPE_SETTLE_TIME
    }
}

pub(super) fn mouse_click_exceeded_slop(event: &ClickEvent) -> bool {
    let ClickEvent::Mouse(event) = event else {
        return false;
    };
    let movement = event.up.position - event.down.position;
    movement.x.abs().max(movement.y.abs()) >= SWIPE_SLOP
}

/// A pending drag or a slide moving horizontally.
pub(super) enum SlideshowSwipe {
    Pressed(Point<Pixels>),
    Dragging {
        origin: Point<Pixels>,
        offset: Pixels,
    },
    Settling {
        from: Pixels,
        to: Pixels,
        neighbor: WallpaperId,
        forward: bool,
        automatic: bool,
        start: Instant,
    },
}

/// Live feed views for the preset coming into view, kept separate from the shown widgets.
pub(super) struct IncomingPanels {
    pub(super) id: WallpaperId,
    pub(super) panels: Vec<Entity<FeedPanelView>>,
}

/// Scroll handles of one page, one for each card stack. The band has up to four.
pub(super) type StackScrolls = [ScrollHandle; 4];

/// Scroll state of the card stacks.
#[derive(Default)]
pub(super) struct CardStacks {
    /// The visible pages. A page that leaves the screen loses its scroll offsets.
    pages: Vec<(WallpaperId, StackScrolls)>,
    drag: Option<StackDrag>,
    /// Feed whose expanded card comes into view with the next frame.
    pub(super) reveal: Cell<Option<FeedId>>,
}

/// A press on a stack that can scroll.
struct StackDrag {
    scroll: ScrollHandle,
    origin: Point<Pixels>,
    start_offset: Pixels,
    scrolling: bool,
}

impl StackDrag {
    fn scroll_to_pointer(&self, position: Point<Pixels>) {
        let y = self.start_offset + position.y - self.origin.y;
        let y = y.clamp(-self.scroll.max_offset().y, px(0.));
        self.scroll.set_offset(point(px(0.), y));
    }
}

impl CardStacks {
    fn keep_pages(&mut self, visible: [Option<WallpaperId>; 2]) {
        self.pages.retain(|(id, _)| visible.contains(&Some(*id)));
        for id in visible.into_iter().flatten() {
            if !self.pages.iter().any(|(page, _)| *page == id) {
                self.pages.push((id, StackScrolls::default()));
            }
        }
    }

    pub(super) fn page_scrolls(&self, id: WallpaperId) -> StackScrolls {
        self.pages
            .iter()
            .find(|(page, _)| *page == id)
            .map(|(_, scrolls)| scrolls.clone())
            .unwrap_or_default()
    }

    fn press_stack(&self, id: WallpaperId, position: Point<Pixels>) -> Option<StackDrag> {
        let scroll = self
            .page_scrolls(id)
            .into_iter()
            .find(|scroll| stack_overflows(scroll) && scroll.bounds().contains(&position))?;
        Some(StackDrag {
            origin: position,
            start_offset: scroll.offset().y,
            scrolling: false,
            scroll,
        })
    }
}

/// Whether a stack has hidden cards. Layout rounding can leave part of a pixel.
pub(super) fn stack_overflows(scroll: &ScrollHandle) -> bool {
    scroll.max_offset().y > px(1.)
}

impl StatusView {
    /// Track drags above the cards that block wallpaper clicks.
    pub(super) fn dashboard_drag_surface(&self, cx: &Context<Self>) -> Div {
        div()
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, event: &MouseDownEvent, _, cx| {
                    view.begin_drag(event.position, cx);
                    view.pointer_pressed = true;
                }),
            )
            .capture_any_mouse_up(cx.listener(|view, event: &MouseUpEvent, window, cx| {
                if event.button == MouseButton::Left {
                    view.finish_dashboard_press(window, cx);
                }
            }))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, _, window, cx| view.finish_dashboard_press(window, cx)),
            )
            .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, window, cx| {
                if event.dragging() {
                    view.move_drag(event.position, window, cx);
                }
            }))
    }

    fn finish_dashboard_press(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.card_stacks.drag = None;
        self.end_swipe(window, cx);
        if self.pointer_pressed {
            self.pointer_pressed = false;
            cx.notify();
        }
    }

    /// Whether a slide is moving horizontally.
    pub(super) fn swipe_in_motion(&self) -> bool {
        matches!(
            self.swipe,
            Some(SlideshowSwipe::Dragging { .. } | SlideshowSwipe::Settling { .. })
        )
    }

    /// Whether the timer started the current transition.
    pub(super) fn automatic_slide_in_motion(&self) -> bool {
        matches!(
            self.swipe,
            Some(SlideshowSwipe::Settling {
                automatic: true,
                ..
            })
        )
    }

    fn slideshow_controls_active(&self) -> bool {
        self.picker.is_some()
            || self.btop.is_some()
            || self.t3_code.as_ref().is_some_and(|t3_code| t3_code.open)
            || self.update_dialog.is_some()
    }

    /// Advance after the slide interval once the next wallpaper is ready.
    pub(super) fn update_slideshow(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.slideshow_controls_active() || self.pointer_pressed || self.swipe_in_motion() {
            return;
        }
        let carousel = self.carousel.read(cx);
        let Some(list) = carousel.playing_playlist() else {
            return;
        };
        let interval = list.slide_duration;
        let wait = interval.saturating_sub(carousel.last_switch.elapsed());
        if !wait.is_zero() {
            self.redraw.redraw_after(wait);
            return;
        }
        if carousel.current != self.wallpaper.shown {
            return;
        }
        let Some(neighbor) = carousel
            .adjacent_slide(true)
            .filter(|id| *id != carousel.current)
        else {
            self.carousel
                .update(cx, |carousel, _| carousel.last_switch = Instant::now());
            self.redraw.redraw_after(interval);
            return;
        };
        if !self.slideshow_image_ready(neighbor, window) {
            return;
        }
        self.swipe = Some(SlideshowSwipe::Settling {
            from: px(0.),
            to: -window.viewport_size().width,
            neighbor,
            forward: true,
            automatic: true,
            start: Instant::now(),
        });
        window.request_animation_frame();
    }

    /// Track a press while a slideshow wallpaper or a card stack can take gestures.
    fn begin_drag(&mut self, position: Point<Pixels>, cx: &Context<Self>) {
        self.swipe_consumed = false;
        self.card_stacks.drag = if self.swipe_in_motion() {
            None
        } else {
            self.card_stacks.press_stack(self.wallpaper.shown, position)
        };
        if !matches!(self.swipe, Some(SlideshowSwipe::Settling { .. }))
            && !self.slideshow_controls_active()
            && self.carousel.read(cx).playing_playlist().is_some()
        {
            self.swipe = Some(SlideshowSwipe::Pressed(position));
        }
    }

    /// Follow the pointer after it exceeds the tap tolerance: vertically with
    /// the pressed card stack, horizontally with the slideshow.
    fn move_drag(&mut self, position: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        if let Some(drag) = self.card_stacks.drag.as_ref().filter(|drag| drag.scrolling) {
            drag.scroll_to_pointer(position);
            cx.notify();
            return;
        }
        let origin = match (&self.swipe, &self.card_stacks.drag) {
            (
                Some(SlideshowSwipe::Pressed(origin) | SlideshowSwipe::Dragging { origin, .. }),
                _,
            ) => *origin,
            (None, Some(drag)) => drag.origin,
            _ => return,
        };
        let delta = position - origin;
        let horizontal = delta.x.abs();
        if !matches!(self.swipe, Some(SlideshowSwipe::Dragging { .. })) {
            let vertical = delta.y.abs();
            if horizontal.max(vertical) < SWIPE_SLOP {
                return;
            }
            if vertical >= horizontal {
                self.swipe = None;
                self.swipe_consumed = true;
                if let Some(drag) = &mut self.card_stacks.drag {
                    drag.scrolling = true;
                    drag.scroll_to_pointer(position);
                    cx.notify();
                }
                return;
            }
            self.card_stacks.drag = None;
            if self.swipe.is_none() {
                return;
            }
        }
        let width = window.viewport_size().width;
        self.swipe = Some(SlideshowSwipe::Dragging {
            origin,
            offset: delta.x.clamp(-width, width),
        });
        cx.notify();
    }

    /// Suppress the tap and continue from the released offset to the selected edge.
    fn end_swipe(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(SlideshowSwipe::Dragging { offset, .. }) = self.swipe else {
            if matches!(self.swipe, Some(SlideshowSwipe::Pressed(_))) {
                self.swipe = None;
            }
            return;
        };
        self.swipe = None;
        self.swipe_consumed = true;
        cx.notify();

        let width = window.viewport_size().width;
        let forward = offset < px(0.);
        let commit = offset.abs() >= (width * 0.2).min(px(120.));
        let Some(neighbor) = self.swipe_neighbor(forward, window, cx) else {
            if commit {
                self.carousel
                    .update(cx, |carousel, _| carousel.step_slideshow(forward));
            }
            return;
        };
        let edge = if forward { -width } else { width };
        self.swipe = Some(SlideshowSwipe::Settling {
            from: offset,
            to: if commit { edge } else { px(0.) },
            neighbor,
            forward,
            automatic: false,
            start: Instant::now(),
        });
    }

    /// Install the destination once its image has covered the window.
    pub(super) fn finish_swipe(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(SlideshowSwipe::Settling {
            to,
            neighbor,
            automatic,
            start,
            ..
        }) = self.swipe
        else {
            return;
        };
        if !self.slideshow_image_ready(neighbor, window) {
            self.swipe = None;
            return;
        }
        if start.elapsed() < slide_settle_time(automatic) {
            window.request_animation_frame();
            return;
        }
        if self.pointer_pressed {
            return;
        }
        self.swipe = None;
        if to != px(0.) {
            if let Some(incoming) = &mut self.incoming_panels
                && incoming.id == neighbor
            {
                std::mem::swap(&mut self.panels, &mut incoming.panels);
                incoming.id = self.wallpaper.shown;
            }
            self.carousel.update(cx, |carousel, _| {
                carousel.current = neighbor;
                carousel.last_switch = Instant::now();
            });
        }
    }

    fn swipe_neighbor(
        &self,
        forward: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<WallpaperId> {
        let carousel = self.carousel.read(cx);
        if carousel.current != self.wallpaper.shown {
            return None;
        }
        let id = carousel.adjacent_slide(forward)?;
        (id != carousel.current && self.slideshow_image_ready(id, window)).then_some(id)
    }

    fn slideshow_image_ready(&self, id: WallpaperId, window: &Window) -> bool {
        id == WallpaperId::PLAIN || self.wallpaper.warm_image(id, window).is_some()
    }

    /// Prepare the destination colors and views once per neighboring preset.
    pub(super) fn prepare_incoming_panels(&mut self, window: &Window, cx: &mut Context<Self>) {
        let incoming = self.slide_positions(window, cx).map(|(_, _, id)| id);
        self.card_stacks
            .keep_pages([Some(self.wallpaper.shown), incoming]);
        let Some(id) = incoming else {
            for (_, details) in self.details.feed_sessions_mut() {
                details.incoming = None;
            }
            return;
        };
        let style = self.carousel.read(cx).wallpaper_style(id);
        for (_, details) in self.details.feed_sessions_mut() {
            if details
                .incoming
                .as_ref()
                .is_none_or(|(current, _)| *current != id)
            {
                let panel = details.panel.clone();
                let incoming = cx.new(|cx| FeedPanelView::new_incoming_detail(&panel, style, cx));
                details.incoming = Some((id, incoming));
            }
        }
        if let Some(incoming) = &mut self.incoming_panels {
            if incoming.id != id {
                incoming.id = id;
                for panel in &incoming.panels {
                    panel.update(cx, |panel, cx| panel.set_panel_style(style, cx));
                }
            }
        } else {
            self.incoming_panels = Some(IncomingPanels {
                id,
                panels: self.panels_for_feeds(Vec::new(), style, cx),
            });
        }
    }

    fn slide_positions(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<(Pixels, bool, WallpaperId)> {
        match self.swipe {
            Some(SlideshowSwipe::Dragging { offset, .. }) => self
                .swipe_neighbor(offset < px(0.), window, cx)
                .map(|id| (offset, offset < px(0.), id)),
            Some(SlideshowSwipe::Settling {
                from,
                to,
                neighbor,
                forward,
                automatic,
                start,
            }) => {
                let settle_time = slide_settle_time(automatic);
                let t = (start.elapsed().as_secs_f32() / settle_time.as_secs_f32()).min(1.);
                let progress = 1. - (1. - t).powi(3);
                Some((from + (to - from) * progress, forward, neighbor))
            }
            _ => None,
        }
    }

    /// Colors of the fixed controls. They follow a slide from one wallpaper to the next.
    pub(super) fn fixed_controls_theme(&self, window: &Window, cx: &Context<Self>) -> StatusTheme {
        let palette = self.wallpaper.style.palette;
        StatusTheme(match self.slide_positions(window, cx) {
            Some((offset, _, id)) => palette.blend(
                self.carousel.read(cx).wallpaper_style(id).palette,
                offset.abs() / window.viewport_size().width,
            ),
            None => palette,
        })
    }

    /// Move each wallpaper, clock, and set of feed cards as one page.
    pub(super) fn slideshow_pages(
        &self,
        window: &Window,
        layout: StatusLayout,
        now: OffsetDateTime,
        cx: &Context<Self>,
    ) -> Div {
        let motion = self.slide_positions(window, cx);
        let width = window.viewport_size().width;
        let page = |left,
                    style: crate::wallpaper::StatusStyle,
                    image: Option<Arc<RenderImage>>,
                    panels: PagePanels<'_>| {
            let theme = StatusTheme(style.palette);
            div()
                .absolute()
                .top_0()
                .left(left)
                .size_full()
                .overflow_hidden()
                .bg(theme.background())
                // Cards inherit this color, so each page needs its own.
                .text_color(theme.text())
                .children(image.map(|image| {
                    img(image)
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                }))
                .child(div().absolute().inset_0().bg(theme.scrim()))
                .child(self.dashboard_content(layout, now, style, panels, cx))
        };
        div()
            .absolute()
            .inset_0()
            .overflow_hidden()
            .child(
                page(
                    motion.map_or(px(0.), |(offset, _, _)| offset),
                    self.wallpaper.style,
                    self.wallpaper.image.clone(),
                    PagePanels {
                        regular: &self.panels,
                        details: &self.details,
                        incoming: None,
                    },
                )
                .id("active-slideshow-page"),
            )
            .children(motion.zip(self.incoming_panels.as_ref()).map(
                |((offset, forward, id), incoming)| {
                    let side = if forward { width } else { -width };
                    let style = self.carousel.read(cx).wallpaper_style(id);
                    page(
                        offset + side,
                        style,
                        self.wallpaper.warm_image(id, window),
                        PagePanels {
                            regular: &incoming.panels,
                            details: &self.details,
                            incoming: Some(id),
                        },
                    )
                    .id("incoming-slideshow-page")
                },
            ))
    }
}
