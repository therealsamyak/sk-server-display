//! Import editor for a local image and its panel layout.

mod editor;

use std::{future::Future, num::NonZeroU32, path::PathBuf};

use anyhow::Context as _;
use gpui::{App, AppContext as _, Context, Entity, EntityId, PathPromptOptions, Window};

use super::{PickerInput, PickerPage, StatusPicker, StatusPickerEvent};
use crate::wallpaper::status_import::{
    ImportedWallpaper, PanelAppearance, PanelPlacement, WallpaperId,
};

/// Unsaved inputs kept when you return from the wallpaper preview.
pub(super) struct WallpaperImportForm {
    existing: Option<NonZeroU32>,
    path: Entity<PickerInput>,
    name: Entity<PickerInput>,
    placement: PanelPlacement,
    appearance: PanelAppearance,
}

impl WallpaperImportForm {
    /// True when the form edits a saved wallpaper.
    pub(super) fn is_edit(&self) -> bool {
        self.existing.is_some()
    }

    fn draft(&self, imports: &[ImportedWallpaper], cx: &App) -> anyhow::Result<ImportedWallpaper> {
        let id = match self.existing {
            Some(id) => id,
            None => ImportedWallpaper::next_import_id(imports)?,
        };
        let path = self.path.read(cx).picker_input_text();
        anyhow::ensure!(
            !path.is_empty(),
            "choose a PNG or JPEG file or enter its path"
        );
        let name = self.name.read(cx).picker_input_text().trim();
        let draft = ImportedWallpaper {
            id,
            name: name.to_owned(),
            path: std::path::absolute(path).context("cannot resolve image path")?,
            placement: self.placement,
            appearance: self.appearance,
        };
        draft.validate_import()?;
        Ok(draft)
    }
}

impl StatusPicker {
    /// Open the editor with a blank import or the selected wallpaper's settings.
    pub(super) fn open_import_form(
        &mut self,
        wallpaper: Option<WallpaperId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = wallpaper
            .and_then(|id| id.find_imported_wallpaper(&self.imports))
            .cloned();
        self.set_page(PickerPage::Import, window, cx);
        let [path, name] = [
            ("Image file", "/path/to/image.jpg"),
            ("Wallpaper name", "Display name"),
        ]
        .map(|(label, placeholder)| {
            cx.new(|cx| PickerInput::new_picker_input(label, placeholder, false, cx))
        });
        if let Some(entry) = &existing {
            for (field, text) in [
                (&path, entry.path.to_string_lossy().into_owned()),
                (&name, entry.name.clone()),
            ] {
                field.update(cx, |field, cx| field.set_picker_input(text, window, cx));
            }
        }
        self.import = Some(WallpaperImportForm {
            existing: existing.as_ref().map(|entry| entry.id),
            path,
            name,
            placement: existing
                .as_ref()
                .map(|entry| entry.placement)
                .unwrap_or_default(),
            appearance: existing
                .as_ref()
                .map(|entry| entry.appearance)
                .unwrap_or_default(),
        });
    }

    /// Identify the current wallpaper import form by its path input.
    pub(crate) fn wallpaper_import_form_id(&self) -> Option<EntityId> {
        self.import.as_ref().map(|form| form.path.entity_id())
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
            result
                .await
                .context("file picker closed")?
                .map(|paths| paths.and_then(|paths| paths.into_iter().next()))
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
        let Some(form) = &self.import else { return };
        if form.path.entity_id() != form_id {
            return;
        }
        match chosen {
            Ok(Some(path)) => {
                if let Err(error) = self.accept_wallpaper_path(path, window, cx) {
                    self.set_save_error(Some(format!("{error:#}")), cx);
                }
            }
            Ok(None) => form
                .path
                .update(cx, |path, cx| path.focus_picker_input(window, cx)),
            Err(error) => self.set_save_error(
                Some(format!(
                    "Could not open the file picker. Enter the image path. {error:#}"
                )),
                cx,
            ),
        }
    }

    fn accept_wallpaper_path(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let form = self.import.as_ref().context("wallpaper editor closed")?;
        let text = path
            .to_str()
            .context("image path contains unsupported characters")?;
        form.path.update(cx, |path, cx| {
            path.set_picker_input(text.to_owned(), window, cx)
        });
        if form.name.read(cx).picker_input_text().is_empty() {
            let name = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("Wallpaper");
            form.name.update(cx, |input, cx| {
                input.set_picker_input(name.to_owned(), window, cx)
            });
        }
        form.name
            .update(cx, |name, cx| name.focus_picker_input(window, cx));
        self.set_save_error(None, cx);
        Ok(())
    }

    fn preview_import(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.import else { return };
        match form.draft(&self.imports, cx) {
            Ok(draft) => {
                self.set_save_error(None, cx);
                cx.emit(StatusPickerEvent::Preview {
                    wallpaper: WallpaperId::Imported(draft.id),
                    draft: Some(draft),
                });
            }
            Err(error) => self.set_save_error(Some(format!("{error:#}")), cx),
        }
    }
}
