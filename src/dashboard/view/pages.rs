//! A wallpaper with its cards is one page. A slide moves the current page out
//! of the window and the next one into it.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    AppContext as _, Context, Div, Entity, IntoElement, ObjectFit, Pixels, RenderImage,
    ScrollHandle, Size, StyledImage as _, Task, Window, div, img, prelude::*, px,
};
use time::OffsetDateTime;

use super::{
    StatusView,
    cards::ExpandedCard,
    gesture::{Gesture, click_was_drag},
    layout::{SCREEN_PADDING, side_area_width},
    settings::PreviewState,
    t3_code_window::T3Code,
};
use crate::{
    dashboard::{
        panel::FeedPanelView,
        redraw::StatusRedrawPause,
        theme::{StatusLayout, StatusTheme},
    },
    metrics::FeedId,
    wallpaper::{
        PLAIN_STATUS_STYLE, StatusStyle, StyleArrangement, WallpaperId, load_status_wallpaper,
        wallpaper_decode_target,
    },
};

/// Time for a released slide to reach its edge.
const SWIPE_SETTLE_TIME: Duration = Duration::from_millis(220);
/// Time for a slide that the timer starts. No finger moves it, so it is slow enough to see.
const AUTOMATIC_SLIDE_TIME: Duration = Duration::from_millis(700);

pub(super) struct Page {
    pub(super) id: WallpaperId,
    pub(super) style: StatusStyle,
    image: Option<Arc<RenderImage>>,
    /// One panel view for each feed, in feed order.
    pub(super) panels: Vec<Entity<FeedPanelView>>,
    /// At most one card in each expansion group.
    pub(super) expanded: Vec<ExpandedCard>,
    /// One for each card stack. The band has up to four.
    pub(super) scrolls: [ScrollHandle; 4],
}

impl Default for Page {
    fn default() -> Self {
        Self {
            id: WallpaperId::PLAIN,
            style: *PLAIN_STATUS_STYLE,
            image: None,
            panels: Vec::new(),
            expanded: Vec::new(),
            scrolls: Default::default(),
        }
    }
}

impl Page {
    pub(super) fn expanded_panel(&self, feed: FeedId) -> Option<&Entity<FeedPanelView>> {
        let mut cards = self.expanded.iter();
        cards.find(|card| card.feed == feed).map(|card| &card.panel)
    }
}

/// Decoded wallpapers for one window size: the shown one, and in a slideshow
/// its neighbors.
#[derive(Default)]
pub(super) struct WallpaperImages {
    target: Size<u32>,
    ready: HashMap<PathBuf, Arc<RenderImage>>,
    /// One image decodes at a time.
    loading: Option<(PathBuf, Task<()>)>,
}

/// A page change that moves by itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Slide {
    neighbor: WallpaperId,
    from: Pixels,
    /// 0 puts the current page back.
    to: Pixels,
    forward: bool,
    start: Instant,
    duration: Duration,
}

/// Where the pages are now.
pub(super) struct SlidePosition {
    offset: Pixels,
    forward: bool,
    neighbor: WallpaperId,
}

impl StatusView {
    /// Decodes the wallpapers again. The shown one stays until its image is ready.
    pub(super) fn reload_wallpapers(&mut self) {
        self.images.target = Size::default();
        self.gesture = Gesture::Idle;
        self.incoming = None;
    }

    /// Shows the chosen wallpaper as soon as its image is ready, and keeps the
    /// images that a slide can need.
    pub(super) fn update_wallpaper(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let carousel = self.parts.carousel.read(cx);
        let preview = self.preview();
        let (id, style, path) = match preview {
            Some(preview) => (preview.id, preview.style, preview.path.clone()),
            None => (
                carousel.current,
                carousel.wallpaper_style(carousel.current),
                carousel.wallpaper_path(carousel.current).map(Into::into),
            ),
        };
        let readable =
            preview.is_none_or(|preview| !matches!(preview.state, PreviewState::Failed(_)));
        let shown = path
            .iter()
            .filter(|_| readable)
            .map(|path| (id, path.clone()));
        let neighbors = carousel.transition_images();
        let wanted: Vec<(WallpaperId, PathBuf)> = shown
            .chain(neighbors.map(|(id, path)| (id, path.to_owned())))
            .collect();
        self.load_images(&wanted, window, cx);
        if readable && self.gesture.is_idle() {
            let image = path
                .as_ref()
                .map(|path| self.images.ready.get(path).cloned());
            // Without a path, the page has a solid background.
            match image {
                Some(None) => {}
                Some(image) => self.show_wallpaper(id, style, image, window, cx),
                None => self.show_wallpaper(id, style, None, window, cx),
            }
        }
    }

    /// Changes the image and the layout together.
    fn show_wallpaper(
        &mut self,
        id: WallpaperId,
        style: StatusStyle,
        image: Option<Arc<RenderImage>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(preview) = self.preview_mut()
            && matches!(preview.state, PreviewState::Loading)
        {
            preview.state = PreviewState::Shown;
        }
        let page = &mut self.page;
        let same_image = page.image.as_ref().map(Arc::as_ptr) == image.as_ref().map(Arc::as_ptr);
        if (page.id, page.style) == (id, style) && same_image {
            return;
        }
        if page.id != id {
            page.id = id;
            page.scrolls = Default::default();
        }
        page.style = style;
        let old = std::mem::replace(&mut page.image, image);
        let expanded = page.expanded.iter().map(|card| &card.panel);
        for panel in page.panels.iter().chain(expanded) {
            panel.update(cx, |panel, cx| panel.set_panel_style(style, cx));
        }
        self.show_window_styles(cx);
        self.release_images(old, window);
    }

    /// Gives the colors of the page to the windows above it.
    fn show_window_styles(&self, cx: &mut Context<Self>) {
        let style = self.page.style;
        if let Some((btop, _)) = &self.btop {
            btop.update(cx, |btop, cx| btop.set_btop_style(style, cx));
        }
        if let T3Code::Ready(Some(t3_code)) = &self.t3_code {
            let theme = StatusTheme(style.palette);
            t3_code
                .view
                .update(cx, |view, cx| view.set_t3_code_theme(theme, cx));
        }
    }

    /// Decodes the first missing image, and frees the images that are not wanted.
    fn load_images(
        &mut self,
        wanted: &[(WallpaperId, PathBuf)],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = wallpaper_decode_target(window.viewport_size(), window.scale_factor());
        let resized = self.images.target != target;
        if resized {
            self.images.target = target;
            self.images.loading = None;
        }
        let unwanted = |path: &PathBuf| resized || !wanted.iter().any(|(_, kept)| kept == path);
        let removed = self.images.ready.extract_if(|path, _| unwanted(path));
        let removed: Vec<_> = removed.map(|(_, image)| image).collect();
        self.release_images(removed, window);

        let ready = &self.images.ready;
        let Some((id, path)) = wanted.iter().find(|(_, path)| !ready.contains_key(path)) else {
            self.images.loading = None;
            return;
        };
        if matches!(&self.images.loading, Some((loading, _)) if loading == path) {
            return;
        }
        let (id, path) = (*id, path.clone());
        let loading = path.clone();
        let task = cx.spawn(async move |view, cx| {
            let file = path.clone();
            let image = cx
                .background_spawn(async move { load_status_wallpaper(&file, target) })
                .await;
            if let Err(error) = view.update(cx, |view, cx| view.image_loaded(id, path, image, cx)) {
                log::debug!("the dashboard closed before its wallpaper loaded: {error:#}");
            }
        });
        self.images.loading = Some((loading, task));
    }

    fn image_loaded(
        &mut self,
        id: WallpaperId,
        path: PathBuf,
        image: anyhow::Result<Arc<RenderImage>>,
        cx: &mut Context<Self>,
    ) {
        self.images.loading = None;
        match image {
            Ok(image) => {
                self.images.ready.insert(path, image);
            }
            Err(error) => {
                log::warn!(
                    "cannot load wallpaper for {}: {error:#}",
                    id.wallpaper_key()
                );
                self.parts.carousel.update(cx, |carousel, _| {
                    if carousel.wallpaper_path(id) == Some(&path) {
                        carousel.skip_failed_wallpaper(id);
                    }
                });
                if let Some(preview) = self.preview_mut()
                    && preview.path.as_ref() == Some(&path)
                {
                    preview.state = PreviewState::Failed(
                        "Could not read the image. Check the file path and choose a valid PNG or JPEG.",
                    );
                }
            }
        }
        cx.notify();
    }

    /// Frees the window's textures of images that no page and no slide can show.
    fn release_images(
        &self,
        images: impl IntoIterator<Item = Arc<RenderImage>>,
        window: &mut Window,
    ) {
        let pages = std::iter::once(&self.page).chain(&self.incoming);
        let used: Vec<_> = pages
            .filter_map(|page| page.image.as_ref())
            .chain(self.images.ready.values())
            .collect();
        for image in images {
            if !used.iter().any(|used| Arc::ptr_eq(used, &image))
                && let Err(error) = window.drop_image(image)
            {
                log::debug!("cannot release a wallpaper: {error:#}");
            }
        }
    }

    /// Whether the slideshow plays and nothing covers it.
    pub(super) fn slideshow_is_free(&self, cx: &Context<Self>) -> bool {
        !self.is_covered()
            && self.btop.is_none()
            && self.t3_code.shown().is_none()
            && self.parts.carousel.read(cx).playing_playlist().is_some()
    }

    /// Advance after the slide interval once the next wallpaper is ready.
    pub(super) fn start_automatic_slide(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.gesture.is_idle()
            || !self.slideshow_is_free(cx)
            || cx.global::<StatusRedrawPause>().0
        {
            return;
        }
        let carousel = self.parts.carousel.read(cx);
        let Some(list) = carousel.playing_playlist() else {
            return;
        };
        let interval = list.slide_duration();
        let wait = interval.saturating_sub(carousel.last_switch.elapsed());
        if !wait.is_zero() {
            self.redraw.redraw_after(wait);
        } else if carousel
            .adjacent_slide(true)
            .is_none_or(|id| id == carousel.current)
        {
            self.parts
                .carousel
                .update(cx, |carousel, _| carousel.last_switch = Instant::now());
            self.redraw.redraw_after(interval);
        } else if let Some(neighbor) = self.ready_neighbor(true, cx) {
            self.gesture = Gesture::Sliding(Slide {
                neighbor,
                from: px(0.),
                to: -window.viewport_size().width,
                forward: true,
                start: Instant::now(),
                duration: AUTOMATIC_SLIDE_TIME,
            });
            window.request_animation_frame();
        }
    }

    /// Continues from the released offset to the selected edge.
    pub(super) fn end_swipe(&mut self, offset: Pixels, window: &Window, cx: &mut Context<Self>) {
        self.gesture = Gesture::Idle;
        cx.notify();
        let width = window.viewport_size().width;
        let forward = offset < px(0.);
        let commit = offset.abs() >= (width * 0.2).min(px(120.));
        let to = match (commit, forward) {
            (false, _) => px(0.),
            (true, true) => -width,
            (true, false) => width,
        };
        if let Some(neighbor) = self.ready_neighbor(forward, cx) {
            self.gesture = Gesture::Sliding(Slide {
                neighbor,
                from: offset,
                to,
                forward,
                start: Instant::now(),
                duration: SWIPE_SETTLE_TIME,
            });
        } else if commit {
            self.step_slideshow(forward, cx);
        }
    }

    fn step_slideshow(&self, forward: bool, cx: &mut Context<Self>) {
        self.parts
            .carousel
            .update(cx, |carousel, _| carousel.step_slideshow(forward));
        cx.notify();
    }

    /// Puts the next page in place once it covers the window.
    pub(super) fn finish_slide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Gesture::Sliding(slide) = self.gesture else {
            return;
        };
        if slide.start.elapsed() < slide.duration {
            window.request_animation_frame();
            return;
        }
        self.gesture = Gesture::Idle;
        if slide.to == px(0.) {
            return;
        }
        self.parts.carousel.update(cx, |carousel, _| {
            carousel.current = slide.neighbor;
            carousel.last_switch = Instant::now();
        });
        if let Some(incoming) = self.incoming.take_if(|page| page.id == slide.neighbor) {
            let old = std::mem::replace(&mut self.page, incoming);
            self.show_window_styles(cx);
            self.release_images(old.image, window);
        }
    }

    /// The page before or after the current one, if its image is ready.
    fn ready_neighbor(&self, forward: bool, cx: &Context<Self>) -> Option<WallpaperId> {
        let carousel = self.parts.carousel.read(cx);
        let id = carousel.adjacent_slide(forward)?;
        let ready = id == WallpaperId::PLAIN
            || carousel
                .wallpaper_path(id)
                .is_some_and(|path| self.images.ready.contains_key(path));
        (ready && id != carousel.current && carousel.current == self.page.id).then_some(id)
    }

    pub(super) fn slide_position(&self, cx: &Context<Self>) -> Option<SlidePosition> {
        match self.gesture {
            Gesture::Idle | Gesture::Pressed(_) | Gesture::Scrolling | Gesture::Flung => None,
            Gesture::Swiping { offset, .. } => {
                let forward = offset < px(0.);
                Some(SlidePosition {
                    offset,
                    forward,
                    neighbor: self.ready_neighbor(forward, cx)?,
                })
            }
            Gesture::Sliding(slide) => {
                let t = slide
                    .start
                    .elapsed()
                    .div_duration_f32(slide.duration)
                    .min(1.);
                let progress = 1. - (1. - t).powi(3);
                Some(SlidePosition {
                    offset: slide.from + (slide.to - slide.from) * progress,
                    forward: slide.forward,
                    neighbor: slide.neighbor,
                })
            }
        }
    }

    /// Makes the next page when a slide starts, with the same cards open.
    pub(super) fn prepare_incoming_page(
        &mut self,
        slide: Option<&SlidePosition>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(slide) = slide else {
            self.incoming = None;
            return;
        };
        let id = slide.neighbor;
        if self.incoming.as_ref().is_some_and(|page| page.id == id) {
            return;
        }
        let carousel = self.parts.carousel.read(cx);
        let style = carousel.wallpaper_style(id);
        let path = carousel.wallpaper_path(id);
        let image = path.and_then(|path| self.images.ready.get(path)).cloned();
        self.incoming = Some(Page {
            id,
            style,
            image,
            panels: self.panels_for_feeds(Vec::new(), style, cx),
            expanded: self.copy_expanded_cards(style, window, cx),
            scrolls: Default::default(),
        });
    }

    /// Colors of the fixed controls. They follow a slide from one wallpaper to the next.
    pub(super) fn toolbar_theme(
        &self,
        slide: Option<&SlidePosition>,
        window: &Window,
        cx: &Context<Self>,
    ) -> StatusTheme {
        let palette = self.page.style.palette;
        StatusTheme(slide.map_or(palette, |slide| {
            let next = self.parts.carousel.read(cx).wallpaper_style(slide.neighbor);
            palette.blend(
                next.palette,
                slide.offset.abs() / window.viewport_size().width,
            )
        }))
    }

    /// Wallpaper tap area behind each side column and window margin.
    pub(super) fn slideshow_edge(
        &self,
        layout: StatusLayout,
        forward: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let column_width = match self.page.style.arrangement {
            StyleArrangement::Band => 0.,
            StyleArrangement::Sides { left, right } => {
                side_area_width(layout, if forward { right } else { left })
            }
        };
        let edge = div()
            .id(("slideshow-edge", usize::from(forward)))
            .absolute()
            .top_0()
            .bottom_0()
            .w(layout.scale(SCREEN_PADDING + column_width))
            .on_click(cx.listener(move |view, event, _, cx| {
                if !view.gesture.is_sliding() && !click_was_drag(event) {
                    view.step_slideshow(forward, cx);
                }
            }));
        if forward {
            edge.right_0()
        } else {
            edge.left_0()
        }
    }

    /// Moves each wallpaper, clock, and set of feed cards as one page.
    pub(super) fn slideshow_pages(
        &self,
        slide: Option<&SlidePosition>,
        layout: StatusLayout,
        now: OffsetDateTime,
        reveal: Option<FeedId>,
        cx: &Context<Self>,
    ) -> Div {
        let draw = |page: &Page, id: &'static str, left: Pixels| {
            let theme = StatusTheme(page.style.palette);
            div()
                .id(id)
                .absolute()
                .top_0()
                .left(left)
                .size_full()
                .overflow_hidden()
                .bg(theme.background())
                // Cards inherit this color, so each page needs its own.
                .text_color(theme.text())
                .children(page.image.clone().map(|image| {
                    img(image)
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                }))
                .child(div().absolute().inset_0().bg(theme.scrim()))
                .child(self.dashboard_content(page, layout, now, reveal, cx))
        };
        let offset = slide.map_or(px(0.), |slide| slide.offset);
        let incoming = slide.zip(self.incoming.as_ref()).map(|(slide, page)| {
            let width = layout.scale(layout.width);
            let side = if slide.forward { width } else { -width };
            draw(page, "incoming-slideshow-page", offset + side)
        });
        div()
            .absolute()
            .inset_0()
            .overflow_hidden()
            .child(draw(&self.page, "active-slideshow-page", offset))
            .children(incoming)
    }
}
