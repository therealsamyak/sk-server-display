//! Loads `config.toml`, and saves changes from the app into its newest version.

use std::{
    fmt,
    io::{self, Write as _},
    path::{Path, PathBuf},
};

use anyhow::{Context as _, bail, ensure};

use super::{
    StatusConfig,
    check::{ConfigProblem, parse_status_config},
    edit::edit_status_config,
};

/// How often a save starts again after another program changed the file.
const SAVE_ATTEMPTS: usize = 5;

/// Default configuration file path, such as
/// `%APPDATA%\server-status-display\config.toml` on Windows.
pub(crate) fn default_status_config_path() -> Option<PathBuf> {
    // Only Linux has a variable for this folder. Desktop QA needs one on each system.
    #[cfg(debug_assertions)]
    if let Some(folder) = std::env::var_os("STATUS_DISPLAY_CONFIG_HOME") {
        return Some(PathBuf::from(folder).join("server-status-display/config.toml"));
    }
    dirs::config_dir().map(|dir| dir.join("server-status-display").join("config.toml"))
}

/// The configuration file in use, and whether it must exist.
#[derive(Clone, Debug)]
pub(crate) struct StatusConfigFile {
    path: Option<PathBuf>,
    explicit: bool,
    loaded: bool,
}

impl StatusConfigFile {
    /// Takes the path from the command line, or the default path of the platform.
    pub(crate) fn new(explicit: Option<PathBuf>) -> Self {
        Self {
            explicit: explicit.is_some(),
            path: explicit.or_else(default_status_config_path),
            loaded: false,
        }
    }

    /// Stands for the default path, whose file need not exist.
    #[cfg(test)]
    pub(crate) fn at_default_path(path: PathBuf) -> Self {
        Self {
            path: Some(path),
            explicit: false,
            loaded: false,
        }
    }

    /// Reuse the original path with the startup requirement.
    #[cfg(target_os = "linux")]
    pub(crate) fn config_for_reload(mut self) -> Self {
        self.loaded = false;
        self
    }

    pub(crate) fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Reads and checks the file. Without a default file, this gives the default
    /// settings. A file that was there before must still exist.
    pub(crate) fn load_status_config(&mut self) -> anyhow::Result<StatusConfig> {
        let Some(text) = self.read_text()? else {
            return Ok(StatusConfig::default());
        };
        let mut config = self.parse(&text)?;
        let folder = self.folder()?;
        let wallpapers = &mut config.wallpapers;
        let images = wallpapers.images.iter_mut().map(|image| &mut image.path);
        for path in wallpapers.presets.iter_mut().chain(images) {
            *path = folder.join(&*path);
        }
        self.loaded = true;
        Ok(config)
    }

    /// Applies one change to the newest version of the file. Everything else in
    /// the file stays as it is. An invalid file is an error and stays as it is.
    ///
    /// `change` can run more than once, because another program can write the
    /// file at the same time.
    pub(crate) fn change_status_config(
        &mut self,
        change: &dyn Fn(&mut StatusConfig) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        let path = self.path.clone().context("no configuration folder")?;
        for _ in 0..SAVE_ATTEMPTS {
            let text = self.read_text()?;
            let old_text = text.as_deref().unwrap_or("");
            let old = self.parse(old_text)?;
            let mut new = old.clone();
            change(&mut new)?;
            self.shorten_new_paths(&old, &mut new)?;
            let new_text = edit_status_config(old_text, &old, &new)
                .with_context(|| format!("cannot save {}", path.display()))?;
            if new_text == old_text
                || replace_file(&path, text.as_deref(), &new_text)
                    .with_context(|| format!("cannot save {}", path.display()))?
            {
                self.loaded |= text.is_some() || new_text != old_text;
                return Ok(());
            }
        }
        bail!("{} keeps changing. Try again.", path.display())
    }

    /// Gives `None` for a missing file that need not exist.
    fn read_text(&self) -> anyhow::Result<Option<String>> {
        let Some(path) = self.path.as_deref() else {
            return Ok(None);
        };
        match std::fs::read_to_string(path) {
            Ok(text) => Ok(Some(text)),
            Err(error)
                if error.kind() == io::ErrorKind::NotFound && !self.explicit && !self.loaded =>
            {
                Ok(None)
            }
            Err(error) => {
                Err(error).with_context(|| format!("cannot read configuration {}", path.display()))
            }
        }
    }

    fn parse(&self, text: &str) -> anyhow::Result<StatusConfig> {
        parse_status_config(text).map_err(|problems| {
            let path = self.path.clone().unwrap_or("config.toml".into());
            ConfigMistakes { path, problems }.into()
        })
    }

    /// Relative paths in the configuration start here.
    fn folder(&self) -> anyhow::Result<PathBuf> {
        let path = self.path.as_deref().context("no configuration folder")?;
        let mut folder = std::path::absolute(path).context("cannot find the configuration")?;
        ensure!(folder.pop(), "the configuration has no folder");
        Ok(folder)
    }

    /// Writes new image paths in the folder of the file as relative paths.
    fn shorten_new_paths(&self, old: &StatusConfig, new: &mut StatusConfig) -> anyhow::Result<()> {
        let folder = self.folder()?;
        for image in &mut new.wallpapers.images {
            if old
                .wallpapers
                .images
                .iter()
                .any(|old| old.path == image.path)
            {
                continue;
            }
            if let Ok(relative) = image.path.strip_prefix(&folder) {
                let parts = relative
                    .components()
                    .map(|part| part.as_os_str().to_str())
                    .collect::<Option<Vec<_>>>()
                    .context("the image path is not valid UTF-8")?;
                image.path = parts.join("/").into();
            }
        }
        Ok(())
    }
}

/// All problems of one file, from top to bottom.
#[derive(Debug)]
struct ConfigMistakes {
    path: PathBuf,
    problems: Vec<ConfigProblem>,
}

impl fmt::Display for ConfigMistakes {
    /// Each line has the file, line, column, key and problem.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, problem) in self.problems.iter().enumerate() {
            let separator = if index == 0 { "" } else { "\n" };
            write!(f, "{separator}{}:{problem}", self.path.display())?;
        }
        Ok(())
    }
}

impl std::error::Error for ConfigMistakes {}

/// Short text on the dashboard while the app cannot use the file.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ConfigNotice {
    pub(crate) title: String,
    pub(crate) detail: String,
}

impl ConfigNotice {
    pub(crate) fn from_error(error: &anyhow::Error) -> Self {
        if let Some(mistakes) = error.downcast_ref::<ConfigMistakes>()
            && let Some(first) = mistakes.problems.first()
        {
            return Self {
                title: match mistakes.problems.len() {
                    1 => "Mistake in the configuration file".into(),
                    count => format!("{count} mistakes in the configuration file"),
                },
                detail: first.short_text(),
            };
        }
        let file_error = error.chain().find_map(|cause| cause.downcast_ref());
        match file_error.map(|error: &io::Error| (error.kind(), error)) {
            Some((io::ErrorKind::NotFound, _)) => Self {
                title: "The configuration file is missing".into(),
                detail: "The dashboard keeps the last settings.".into(),
            },
            Some((_, error)) => Self {
                title: "Cannot read the configuration file".into(),
                detail: error.to_string(),
            },
            None => Self {
                title: "Cannot use the configuration file".into(),
                detail: "The log has the reason.".into(),
            },
        }
    }
}

/// Replaces the file in one step if it still has the `old` text. Returns
/// `false` if another program changed it.
fn replace_file(path: &Path, old: Option<&str>, new: &str) -> anyhow::Result<bool> {
    // Replace the file that a link points to, not the link.
    let target = match path.canonicalize() {
        Ok(target) => target,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            ensure!(!path.is_symlink(), "the link points to a missing file");
            path.to_owned()
        }
        Err(error) => return Err(error.into()),
    };
    let folder = match target.parent() {
        Some(folder) if !folder.as_os_str().is_empty() => folder,
        _ => Path::new("."),
    };
    std::fs::create_dir_all(folder).context("cannot create the folder")?;
    let mut file = tempfile::NamedTempFile::new_in(folder).context("cannot write to the folder")?;
    file.write_all(new.as_bytes())?;
    if old.is_some() {
        let permissions = std::fs::metadata(&target)?.permissions();
        ensure!(!permissions.readonly(), "the file is read-only");
        file.as_file().set_permissions(permissions)?;
    }
    file.as_file().sync_all()?;
    let Some(old) = old else {
        return match file.persist_noclobber(&target) {
            Ok(_) => Ok(true),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(error.error.into()),
        };
    };
    if !std::fs::read(&target).is_ok_and(|text| text == old.as_bytes()) {
        return Ok(false);
    }
    file.persist(&target).map_err(|error| error.error)?;
    Ok(true)
}
