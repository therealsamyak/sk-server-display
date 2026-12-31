//! Form to import a local image, or to edit its name and panel layout.

use std::{future::Future, path::PathBuf};

use anyhow::Context as _;
use gpui::{
    App, AppContext as _, Context, Div, Entity, EntityId, PathPromptOptions, Window, div,
    prelude::*, px, rgb,
};

use super::{InputKind, PickerInput, PickerPage, StatusPicker, StatusPickerEvent, controls::*};
use crate::{
    config::{ImportedWallpaper, check_image_name},
    wallpaper::import::{ImageId, PanelAppearance, PanelPlacement, WallpaperId},
};

/// Unsaved inputs. They stay while the preview is open.
pub(super) struct ImportForm {
    /// The saved image that the form edits.
    pub(super) existing: Option<ImageId>,
    path: Entity<PickerInput>,
    name: Entity<PickerInput>,
    placement: PanelPlacement,
    appearance: PanelAppearance,
}

impl ImportForm {
    fn draft(&self, images: &[ImportedWallpaper], cx: &App) -> anyhow::Result<ImportedWallpaper> {
        let path = self.path.read(cx).picker_input_text();
        anyhow::ensure!(
            !path.is_empty(),
            "choose a PNG or JPEG file or enter its path"
        );
        let name = self.name.read(cx).picker_input_text().trim();
        check_image_name(name).context("wallpaper name")?;
        let id = self
            .existing
            .unwrap_or_else(|| ImageId::from_image_name(name, images));
        Ok(ImportedWallpaper {
            id,
            // The ID is the default name.
            name: (name != id.text()).then(|| name.to_owned()),
            path: std::path::absolute(path).context("cannot resolve image path")?,
            placement: self.placement,
            appearance: self.appearance,
        })
    }
}

impl StatusPicker {
    /// Opens a blank form, or one with the settings of a saved image.
    pub(super) fn open_import_form(
        &mut self,
        image: Option<&ImportedWallpaper>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut input = |label, hint, text| {
            cx.new(|cx| PickerInput::new(label, hint, InputKind::Text, text, cx))
        };
        let path = image.map(|image| image.path.to_string_lossy().into_owned());
        let name = image.map(|image| image.wallpaper_name().to_owned());
        let (placement, appearance) = image.map_or_else(Default::default, |image| {
            (image.placement, image.appearance)
        });
        let form = ImportForm {
            existing: image.map(|image| image.id),
            path: input("Image file", "/path/to/image.jpg", path.unwrap_or_default()),
            name: input("Wallpaper name", "Display name", name.unwrap_or_default()),
            placement,
            appearance,
        };
        self.set_page(PickerPage::Import(form), window, cx);
    }

    fn import_form(&self) -> Option<&ImportForm> {
        if let PickerPage::Import(form) = &self.page {
            Some(form)
        } else {
            None
        }
    }

    /// Identify the current wallpaper import form by its path input.
    pub(crate) fn wallpaper_import_form_id(&self) -> Option<EntityId> {
        self.import_form().map(|form| form.path.entity_id())
    }

    /// Capture the platform's active window before waiting for the image path.
    pub(crate) fn choose_wallpaper_file(
        cx: &App,
    ) -> impl Future<Output = anyhow::Result<Option<PathBuf>>> + use<> {
        let result = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose wallpaper".into()),
        });
        async move {
            let paths = result.await.context("file picker closed")??;
            Ok(paths.and_then(|paths| paths.into_iter().next()))
        }
    }

    /// Open the file chooser from an ordinary dashboard window.
    pub(crate) fn prompt_wallpaper_file(&self, cx: &mut Context<Self>) {
        let Some(form) = self.wallpaper_import_form_id() else {
            return;
        };
        let request = Self::choose_wallpaper_file(cx);
        cx.spawn(async move |picker, cx| {
            let chosen = request.await;
            if let Err(error) = picker.update_in(cx, |picker, window, cx| {
                picker.apply_wallpaper_file(form, chosen, window, cx);
            }) {
                log::debug!("wallpaper picker closed: {error:#}");
            }
        })
        .detach();
    }

    /// Apply the chooser result when its originating import form is still open.
    pub(crate) fn apply_wallpaper_file(
        &mut self,
        form_id: EntityId,
        chosen: anyhow::Result<Option<PathBuf>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let form = self.import_form();
        let Some(form) = form.filter(|form| form.path.entity_id() == form_id) else {
            return;
        };
        let path = match chosen {
            Ok(Some(path)) => path,
            Ok(None) => {
                let path = form.path.clone();
                path.update(cx, |path, cx| path.focus_picker_input(window, cx));
                return;
            }
            Err(error) => {
                let problem = "Could not open the file picker. Enter the image path.";
                self.set_save_error(Some(format!("{problem} {error:#}")), cx);
                return;
            }
        };
        let Some(text) = path.to_str() else {
            let problem = "image path contains unsupported characters";
            self.set_save_error(Some(problem.into()), cx);
            return;
        };
        form.path.update(cx, |input, cx| {
            input.set_picker_input(text.to_owned(), cx);
        });
        let stem = path.file_stem().and_then(|stem| stem.to_str());
        form.name.update(cx, |input, cx| {
            if input.picker_input_text().is_empty() {
                input.set_picker_input(stem.unwrap_or("Wallpaper").to_owned(), cx);
            }
            input.focus_picker_input(window, cx);
        });
        self.set_save_error(None, cx);
    }

    fn preview_import(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.import_form() else {
            return;
        };
        let draft = form.draft(&self.config.wallpapers.images, cx);
        self.save_error = draft.as_ref().err().map(|error| format!("{error:#}"));
        if let Ok(draft) = draft {
            cx.emit(StatusPickerEvent::Preview {
                wallpaper: WallpaperId::Imported(draft.id),
                draft: Some(draft),
            });
        }
        cx.notify();
    }

    pub(super) fn import_editor(&self, form: &ImportForm, cx: &mut Context<Self>) -> Div {
        let placements = [
            (PanelPlacement::Bottom, "Bottom"),
            (PanelPlacement::Left, "Left"),
            (PanelPlacement::Right, "Right"),
            (PanelPlacement::Split, "Split"),
        ];
        let placements = import_options(placements, form.placement, |form| &mut form.placement, cx);
        let appearances = [
            (PanelAppearance::Glass, "Glass"),
            (PanelAppearance::Opaque, "Opaque"),
        ];
        let appearances = import_options(
            appearances,
            form.appearance,
            |form| &mut form.appearance,
            cx,
        );
        let browse = button(
            "browse-wallpaper",
            "Browse local files…",
            ButtonTone::Normal,
        )
        .on_click(cx.listener(|_, _, _, cx| cx.emit(StatusPickerEvent::Browse)));
        let preview = button("preview-import", "Preview wallpaper", ButtonTone::Primary)
            .on_click(cx.listener(|picker, _, _, cx| picker.preview_import(cx)));
        let image = picker_column()
            .gap_4()
            .child(semibold("Local image").text_lg())
            .child(
                field_label("Image file")
                    .child(form.path.clone())
                    .child(browse)
                    .child(settings_help(
                        "Choose a PNG or JPEG, or enter its path. Keep the file at this location.",
                    )),
            )
            .child(field_label("Wallpaper name").child(form.name.clone()));
        let panel = picker_column()
            .gap_4()
            .border_t_1()
            .border_color(rgb(PICKER_BORDER))
            .pt_5()
            .child(semibold("Status panel").text_lg())
            .child(settings_help(
                "Choose where the status panel appears and how it looks.",
            ))
            .child(field_label("Placement").child(placements))
            .child(field_label("Appearance").child(appearances));
        let fields = picker_column()
            .w_full()
            .max_w(px(680.))
            .mx_auto()
            .gap_5()
            .p_5()
            .rounded_md()
            .border_1()
            .border_color(rgb(PICKER_BORDER))
            .bg(rgb(PICKER_SURFACE))
            .child(image)
            .child(panel);
        let actions = div()
            .flex()
            .w_full()
            .max_w(px(680.))
            .mx_auto()
            .justify_end()
            .child(preview);
        picker_column()
            .min_h_0()
            .flex_1()
            .child(
                scroll_area("wallpaper-editor-fields", &self.scroll)
                    .p_5()
                    .child(fields),
            )
            .child(picker_scroll_bar("import-scroll-bar", &self.scroll))
            // Keep the action visible when tabbing through a short window.
            .child(
                div()
                    .flex_none()
                    .border_t_1()
                    .border_color(rgb(PICKER_BORDER))
                    .px_5()
                    .py_3()
                    .child(actions),
            )
    }
}

fn import_options<T: Copy + PartialEq + 'static>(
    options: impl IntoIterator<Item = (T, &'static str)>,
    selected: T,
    field: fn(&mut ImportForm) -> &mut T,
    cx: &mut Context<StatusPicker>,
) -> Div {
    wrapping_picker_row().children(options.into_iter().map(|(value, label)| {
        choice_button(label, label, value == selected).on_click(cx.listener(
            move |picker, _, _, cx| {
                if let PickerPage::Import(form) = &mut picker.page {
                    *field(form) = value;
                    cx.notify();
                }
            },
        ))
    }))
}

fn field_label(label: &'static str) -> Div {
    picker_column().gap_2().child(div().child(label))
}
