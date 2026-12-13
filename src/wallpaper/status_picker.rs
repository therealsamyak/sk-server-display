//! Wallpaper gallery and slideshow editor.

mod status_picker_advanced;
mod status_picker_gallery;
mod status_picker_import;
mod status_picker_input;
mod status_picker_slideshows;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{
    AppContext as _, BoxShadow, Context, Div, ElementId, Entity, EventEmitter, FocusHandle,
    FontWeight, KeyDownEvent, ObjectFit, Pixels, Render, RenderImage, Role, ScrollHandle,
    SharedString, Stateful, StyledImage as _, Subscription, Window, div, img, prelude::*, px, rgb,
    rgba,
};

use crate::{
    platform::{PresenceSettings, StatusPresence},
    status_fonts::STATUS_SANS_FONT_FAMILY,
    wallpaper::status_import::{ImportedWallpaper, WallpaperId},
    wallpaper::status_playlist::{
        PlaylistChoice, PlaylistSettings, StatusPlayback, StatusPlaylist,
    },
    wallpaper::status_style::StatusStyleName,
};

use self::{
    status_picker_input::PickerInput,
    status_picker_slideshows::{INTERVAL_FIELDS, NameForm},
};

const PICKER_BG: u32 = 0x10151e;
const PICKER_SURFACE: u32 = 0x1a2330;
const PICKER_HOVER: u32 = 0x2a394a;
const PICKER_SELECTED: u32 = 0x203e54;
const PICKER_BORDER: u32 = 0x364454;
const PICKER_TEXT: u32 = 0xe8edf2;
const PICKER_MUTED: u32 = 0xa3b3c4;
const PICKER_FOCUS: u32 = 0x8dd6ff;
const PICKER_ERROR: u32 = 0xffb3ab;
const PICKER_TABS: [(PickerPage, &str, &str); 4] = [
    (PickerPage::Presets, "presets-tab", "Presets"),
    (PickerPage::Slideshows, "slideshows-tab", "Slideshows"),
    (PickerPage::Styles, "styles-tab", "Wallpapers"),
    (PickerPage::Advanced, "advanced-tab", "Advanced"),
];
/// User actions that affect the status display or saved slideshow settings.
pub enum StatusPickerEvent {
    /// Open the wallpaper file chooser.
    Browse,
    /// Show a style and its wallpaper in full-screen preview.
    Preview {
        wallpaper: WallpaperId,
        draft: Option<ImportedWallpaper>,
    },
    /// Persist edits to Favorites and custom slideshows.
    Save {
        /// The full slideshow collection after the edit.
        settings: PlaylistSettings,
        /// The old and new names when the edit renames a custom slideshow.
        rename: Option<(String, String)>,
    },
    /// Start playing the selected slideshow.
    Play {
        /// Slideshow to start.
        choice: PlaylistChoice,
        /// Settings to persist with the playback selection.
        settings: PlaylistSettings,
    },
    /// Persist and apply the camera sleep settings.
    SavePresence { settings: PresenceSettings },
    /// Persist and apply the hide app icon choice.
    SaveAppIcon { hidden: bool },
    /// Close the picker.
    Cancel,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PickerPage {
    Styles,
    Presets,
    Import,
    Slideshows,
    AddStyles,
    Advanced,
}

enum WallpaperThumbnail {
    Ready(Arc<RenderImage>),
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ButtonTone {
    Normal,
    Selected,
    Primary,
    Disabled,
}

/// Native style picker overlay, with a gallery and a slideshow editor.
pub struct StatusPicker {
    active: WallpaperId,
    presets: Option<Arc<HashMap<StatusStyleName, PathBuf>>>,
    imports: Vec<ImportedWallpaper>,
    thumbnails: HashMap<WallpaperId, WallpaperThumbnail>,
    import: Option<status_picker_import::WallpaperImportForm>,
    settings: PlaylistSettings,
    page: PickerPage,
    playlist: PlaylistChoice,
    name_form: Option<NameForm>,
    focus: FocusHandle,
    name: Entity<PickerInput>,
    interval: [Entity<PickerInput>; 3],
    presence: Entity<StatusPresence>,
    presence_timeout: [Entity<PickerInput>; 2],
    presence_validation: Option<&'static str>,
    /// Hide the Dock icon or taskbar button.
    app_icon_hidden: bool,
    list_scroll: ScrollHandle,
    search: Entity<PickerInput>,
    search_query: String,
    _search_changes: Subscription,
    gallery_scroll: ScrollHandle,
    gallery_press: Option<(Pixels, Pixels)>,
    gallery_dragged: bool,
    validation: Option<&'static str>,
    save_error: Option<String>,
    _presence_changes: Subscription,
}

impl EventEmitter<StatusPickerEvent> for StatusPicker {}

impl StatusPicker {
    /// Opens the style picker and starts decoding wallpaper thumbnails on a background thread.
    pub fn new_status_picker(
        active: WallpaperId,
        presets: Option<Arc<HashMap<StatusStyleName, PathBuf>>>,
        state: StatusPlayback,
        presence: Entity<StatusPresence>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let StatusPlayback {
            hide_app_icon: app_icon_hidden,
            settings,
            imports,
            ..
        } = state;
        let focus = cx.focus_handle();
        let presence_changes = cx.observe(&presence, |_, _, cx| cx.notify());
        focus.focus(window, cx);
        let page = if presets.is_some() {
            PickerPage::Presets
        } else {
            PickerPage::Styles
        };
        let search = cx.new(|cx| {
            PickerInput::new_picker_input("Search wallpapers", "Search wallpapers…", false, cx)
        });
        let search_changes = cx.observe(&search, |picker, input, cx| {
            let query = input.read(cx).picker_input_text().trim().to_lowercase();
            if picker.search_query != query {
                picker.search_query = query;
                picker.gallery_scroll.set_offset(Default::default());
            }
            cx.notify();
        });
        let mut picker = Self {
            search,
            search_query: String::new(),
            _search_changes: search_changes,
            active,
            presets,
            imports,
            import: None,
            thumbnails: HashMap::new(),
            settings,
            page,
            playlist: PlaylistChoice::Favorites,
            name_form: None,
            focus,
            name: cx.new(|cx| PickerInput::new_picker_input("Slideshow name", "Name", false, cx)),
            interval: numeric_inputs(INTERVAL_FIELDS, cx),
            presence,
            presence_timeout: numeric_inputs(status_picker_advanced::PRESENCE_TIMEOUT_FIELDS, cx),
            presence_validation: None,
            app_icon_hidden,
            list_scroll: ScrollHandle::new(),
            gallery_scroll: ScrollHandle::new(),
            gallery_press: None,
            gallery_dragged: false,
            validation: None,
            save_error: None,
            _presence_changes: presence_changes,
        };
        picker.reset_interval(window, cx);
        picker.reset_presence_timeout(window, cx);
        picker.load_thumbnails(cx);
        cx.on_release(|picker, cx| {
            picker
                .presence
                .update(cx, |presence, cx| presence.set_presence_preview(false, cx));
            for thumbnail in picker.thumbnails.values() {
                if let WallpaperThumbnail::Ready(image) = thumbnail {
                    cx.drop_image(image.clone(), None);
                }
            }
        })
        .detach();
        picker
    }

    /// Restores keyboard focus when returning from a full-screen preview.
    pub fn focus_status_picker(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }

    /// Shows a slideshow persistence error above the current picker page.
    pub fn set_save_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.save_error = error;
        cx.notify();
    }

    fn wallpaper_path(&self, style: WallpaperId) -> Option<&Path> {
        style.wallpaper_path(self.presets.as_deref(), &self.imports)
    }

    fn preview_available(&self, style: WallpaperId) -> bool {
        style == WallpaperId::PLAIN
            || (self.wallpaper_path(style).is_some()
                && !matches!(
                    self.thumbnails.get(&style),
                    Some(WallpaperThumbnail::Failed)
                ))
    }

    fn wallpaper_title(&self, style: WallpaperId) -> String {
        style
            .find_imported_wallpaper(&self.imports)
            .map_or_else(|| style.wallpaper_title(), |entry| entry.name.clone())
    }

    fn selected_playlist(&self) -> Option<&StatusPlaylist> {
        self.settings.selected_playlist(&self.playlist)
    }

    fn selected_playlist_mut(&mut self) -> Option<&mut StatusPlaylist> {
        match &self.playlist {
            PlaylistChoice::All => None,
            PlaylistChoice::Favorites => Some(&mut self.settings.favorites),
            PlaylistChoice::Custom(name) => self
                .settings
                .slideshows
                .iter_mut()
                .find(|playlist| &playlist.name == name),
        }
    }

    fn save(&self, rename: Option<(String, String)>, cx: &mut Context<Self>) {
        cx.emit(StatusPickerEvent::Save {
            settings: self.settings.clone(),
            rename,
        });
        cx.notify();
    }

    fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page == PickerPage::Import {
            self.set_page(PickerPage::Styles, window, cx);
        } else {
            cx.emit(StatusPickerEvent::Cancel);
        }
    }

    fn set_page(&mut self, page: PickerPage, window: &mut Window, cx: &mut Context<Self>) {
        if self.page != page {
            self.search.update(cx, |input, cx| {
                input.set_picker_input(String::new(), window, cx)
            });
            self.gallery_scroll.set_offset(Default::default());
        }
        self.page = page;
        self.gallery_press = None;
        self.gallery_dragged = false;
        self.import = None;
        self.clear_name_form();
        if page == PickerPage::Advanced {
            self.open_advanced_page(window, cx);
        }
        self.presence.update(cx, |presence, cx| {
            presence.set_presence_preview(page == PickerPage::Advanced, cx)
        });
        self.focus_status_picker(window, cx);
        cx.notify();
    }

    fn toggle_style(&mut self, style: WallpaperId, cx: &mut Context<Self>) {
        let can_add = self.preview_available(style);
        let styles = match self.page {
            PickerPage::Styles | PickerPage::Presets => &mut self.settings.favorites.styles,
            PickerPage::AddStyles => {
                let Some(playlist) = self.selected_playlist_mut() else {
                    return;
                };
                &mut playlist.styles
            }
            PickerPage::Slideshows | PickerPage::Import | PickerPage::Advanced => return,
        };
        if let Some(index) = styles.iter().position(|entry| *entry == style) {
            styles.remove(index);
        } else if can_add {
            styles.push(style);
        } else {
            return;
        }
        self.save(None, cx);
    }

    fn picker_header(&self, cx: &mut Context<Self>) -> Div {
        let title = if self.page == PickerPage::Import {
            let editing = self.import.as_ref().is_some_and(|form| form.is_edit());
            picker_heading(if editing {
                "Edit wallpaper"
            } else {
                "Import wallpaper"
            })
        } else {
            wrapping_picker_row()
                .items_center()
                .gap_5()
                .child(picker_heading("Settings"))
                .child(self.picker_tabs(cx))
        };
        let actions = wrapping_picker_row()
            .when(self.page == PickerPage::Styles, |actions| {
                actions.child(
                    button("import-wallpaper", "Import image", ButtonTone::Primary).on_click(
                        cx.listener(|picker, _, window, cx| {
                            picker.open_import_form(None, window, cx);
                        }),
                    ),
                )
            })
            .child(
                button(
                    "close-style-picker",
                    if self.page == PickerPage::Import {
                        "Cancel"
                    } else {
                        "Close"
                    },
                    ButtonTone::Normal,
                )
                .on_click(cx.listener(|picker, _, window, cx| picker.close_picker(window, cx))),
            );
        picker_heading_row()
            .flex_wrap()
            .px_5()
            .py_3()
            .border_b_1()
            .border_color(rgb(PICKER_BORDER))
            .child(title)
            .child(actions)
    }

    fn picker_tabs(&self, cx: &mut Context<Self>) -> Div {
        let selected_page = if self.page == PickerPage::AddStyles {
            PickerPage::Slideshows
        } else {
            self.page
        };
        wrapping_picker_row().children(
            PICKER_TABS
                .into_iter()
                .filter(|(page, _, _)| *page != PickerPage::Presets || self.presets.is_some())
                .map(|(page, id, label)| {
                    let selected = page == selected_page;
                    button(id, label, selected_tone(selected))
                        .aria_selected(selected)
                        .border_color(rgb(if selected { PICKER_FOCUS } else { PICKER_BG }))
                        .text_color(rgb(if selected { PICKER_FOCUS } else { PICKER_MUTED }))
                        .when(!selected, |tab| tab.bg(rgb(PICKER_BG)))
                        .font_weight(FontWeight::SEMIBOLD)
                        .on_click(cx.listener(move |picker, _, window, cx| {
                            picker.set_page(page, window, cx);
                        }))
                }),
        )
    }

    fn duration_editor<'a>(
        title: &'static str,
        fields: impl IntoIterator<Item = (&'a Entity<PickerInput>, (&'static str, u32))>,
        (save, validation): (Stateful<Div>, Option<&'static str>),
        cx: &mut Context<Self>,
    ) -> Div {
        picker_column()
            .gap_2()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(
                wrapping_picker_row()
                    .items_end()
                    .children(
                        fields.into_iter().map(|(input, (label, limit))| {
                            Self::number_field(input, label, limit, cx)
                        }),
                    )
                    .child(save),
            )
            .children(validation.map(validation_notice))
    }

    /// Numeric input with decrease and increase buttons.
    fn number_field(
        input: &Entity<PickerInput>,
        label: &'static str,
        limit: u32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let field = input.clone();
        div()
            .id(label)
            .flex()
            .flex_col()
            .gap_1()
            .w(px(96.))
            .child(div().text_sm().text_color(rgb(PICKER_MUTED)).child(label))
            .child(input.clone())
            .child(
                div().flex().justify_between().gap_1().children(
                    [("Decrease", "−"), ("Increase", "+")]
                        .into_iter()
                        .map(|(action, glyph)| {
                            let field = field.clone();
                            button(action, glyph, ButtonTone::Normal)
                                .w(px(46.))
                                .aria_label(format!("{action} {}", label.to_lowercase()))
                                .on_click(cx.listener(move |_, _, window, cx| {
                                    field.update(cx, |field, cx| {
                                        let previous =
                                            field.picker_input_text().parse::<u32>().unwrap_or(0);
                                        let value = if glyph == "+" {
                                            previous.saturating_add(1)
                                        } else {
                                            previous.saturating_sub(1)
                                        }
                                        .min(limit);
                                        field.set_picker_input(value.to_string(), window, cx);
                                    });
                                }))
                        }),
                ),
            )
    }
}

impl Render for StatusPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let compact = viewport.width < px(720.);
        let inset = if compact || viewport.height < px(520.) {
            8.
        } else {
            36.
        };
        let width = (f32::from(viewport.width) - 2. * inset).clamp(1., 1232.);
        div()
            .id("status-picker-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x070b13bd))
            .role(Role::Dialog)
            .aria_label("Settings")
            .track_focus(&self.focus)
            .tab_group()
            .on_key_down(cx.listener(|picker, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "f" if (event.keystroke.modifiers.control
                        || event.keystroke.modifiers.platform)
                        && picker.has_gallery_search() =>
                    {
                        picker
                            .search
                            .update(cx, |input, cx| input.focus_picker_input(window, cx));
                        window.prevent_default();
                    }
                    "escape" => picker.close_picker(window, cx),
                    "tab" if event.keystroke.modifiers.shift => window.focus_prev(cx),
                    "tab" => window.focus_next(cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(
                picker_column()
                    .w(px(width))
                    .h((viewport.height - px(2. * inset)).max(px(1.)))
                    .min_h_0()
                    .rounded_xl()
                    .shadow_lg()
                    .border_1()
                    .border_color(rgb(PICKER_BORDER))
                    .bg(rgb(PICKER_BG))
                    .overflow_hidden()
                    .font_family(STATUS_SANS_FONT_FAMILY)
                    .text_size(px(15.))
                    .line_height(px(20.))
                    .text_color(rgb(PICKER_TEXT))
                    .child(self.picker_header(cx))
                    .children(
                        self.save_error.as_ref().map(|error| {
                            div().px_5().py_2().child(validation_notice(error.clone()))
                        }),
                    )
                    .child(match self.page {
                        PickerPage::Styles | PickerPage::Presets | PickerPage::AddStyles => {
                            self.gallery(width, cx)
                        }
                        PickerPage::Import => self.import_editor(cx),
                        PickerPage::Slideshows => self.slideshows(compact, cx),
                        PickerPage::Advanced => self.advanced_page(cx),
                    }),
            )
    }
}

fn picker_column() -> Div {
    div().flex().flex_col()
}

fn wrapping_picker_row() -> Div {
    div().flex().flex_wrap().gap_2()
}

fn picker_heading_row() -> Div {
    div().flex().items_center().justify_between().gap_2()
}

fn wallpaper_grid(columns: u16) -> Div {
    div().grid().grid_cols(columns).gap_3()
}

fn wallpaper_card() -> Div {
    div()
        .min_w_0()
        .overflow_hidden()
        .rounded_lg()
        .border_1()
        .border_color(rgb(PICKER_BORDER))
        .bg(rgb(PICKER_SURFACE))
}

fn wallpaper_thumbnail(image: &Arc<RenderImage>) -> impl IntoElement {
    img(image.clone()).size_full().object_fit(ObjectFit::Cover)
}

fn numeric_inputs<const N: usize>(
    fields: [(&'static str, u32); N],
    cx: &mut Context<StatusPicker>,
) -> [Entity<PickerInput>; N] {
    fields.map(|(label, _)| cx.new(|cx| PickerInput::new_picker_input(label, "0", true, cx)))
}

fn write_numeric_inputs<const N: usize>(
    fields: &[Entity<PickerInput>; N],
    values: [u32; N],
    window: &Window,
    cx: &mut Context<StatusPicker>,
) {
    for (field, value) in fields.iter().zip(values) {
        field.update(cx, |field, cx| {
            field.set_picker_input(value.to_string(), window, cx)
        });
    }
}

fn read_numeric_input(text: &str) -> Option<u32> {
    if text.is_empty() {
        Some(0)
    } else {
        text.parse().ok()
    }
}

fn artwork_status(label: &'static str) -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .bg(rgb(PICKER_BG))
                .text_color(rgb(PICKER_MUTED))
                .text_xs()
                .rounded_md()
                .px_2()
                .py_1()
                .child(label),
        )
}

fn picker_heading(label: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .max_w_full()
        .truncate()
        .text_size(px(24.))
        .line_height(px(30.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label.into())
}

fn validation_notice(label: impl Into<SharedString>) -> Div {
    div().text_color(rgb(PICKER_ERROR)).child(label.into())
}

const fn selected_tone(selected: bool) -> ButtonTone {
    if selected {
        ButtonTone::Selected
    } else {
        ButtonTone::Normal
    }
}

fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    tone: ButtonTone,
) -> Stateful<Div> {
    let label = label.into();
    let (background, ink) = match tone {
        ButtonTone::Normal => (PICKER_SURFACE, PICKER_TEXT),
        ButtonTone::Selected => (PICKER_SELECTED, PICKER_FOCUS),
        ButtonTone::Primary => (PICKER_FOCUS, PICKER_BG),
        ButtonTone::Disabled => (PICKER_BG, PICKER_MUTED),
    };
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .flex()
        .h(px(44.))
        .flex_none()
        .items_center()
        .justify_center()
        .rounded_md()
        .border_1()
        .border_color(rgb(match tone {
            ButtonTone::Selected | ButtonTone::Primary => PICKER_FOCUS,
            _ => PICKER_BORDER,
        }))
        .bg(rgb(background))
        .text_color(rgb(ink))
        .text_sm()
        .px_3()
        .child(div().truncate().child(label))
        .when(tone != ButtonTone::Disabled, |button| {
            let hover = if tone == ButtonTone::Primary {
                PICKER_TEXT
            } else {
                PICKER_HOVER
            };
            button
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .hover(move |style| style.bg(rgb(hover)))
                .focus_visible(|style| {
                    style.shadow(vec![
                        BoxShadow::new(px(0.), px(0.), rgb(PICKER_TEXT).into())
                            .spread_radius(px(2.)),
                    ])
                })
        })
}
