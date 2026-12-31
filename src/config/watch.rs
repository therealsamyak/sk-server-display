//! Decides when an edit of `config.toml` or a change in the presets folder is
//! ready to use.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use crate::wallpaper::style_wallpaper_files;

/// Time between two looks at the files.
const LOOK_INTERVAL: Duration = Duration::from_secs(1);
/// Time without a change before the app reads a changed file.
const SETTLE_TIME: Duration = Duration::from_millis(250);

/// What one look at the file shows, without a read. A link shows its target.
#[derive(Clone, Copy, Debug, PartialEq)]
enum FileFacts {
    Missing,
    File {
        modified: Option<SystemTime>,
        length: u64,
        /// Another file with the same name has another number. 0 on Windows.
        inode: u64,
    },
}

impl FileFacts {
    fn of(path: &Path) -> Self {
        let Ok(file) = std::fs::metadata(path) else {
            return Self::Missing;
        };
        Self::from_metadata(file)
    }

    fn from_metadata(file: std::fs::Metadata) -> Self {
        Self::File {
            modified: file.modified().ok(),
            length: file.len(),
            #[cfg(unix)]
            inode: std::os::unix::fs::MetadataExt::ino(&file),
            #[cfg(not(unix))]
            inode: 0,
        }
    }

    fn is_empty_file(self) -> bool {
        matches!(self, Self::File { length: 0, .. })
    }
}

/// One look at the configuration file and at the images in the presets folder.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct WatchedFiles {
    config: FileFacts,
    /// Empty without a folder, or while the app cannot read it.
    presets: BTreeMap<PathBuf, FileFacts>,
}

impl WatchedFiles {
    pub(crate) fn look_at_files(config: &Path, presets: Option<&Path>) -> Self {
        let images = presets.and_then(|folder| style_wallpaper_files(folder).ok());
        Self {
            config: FileFacts::of(config),
            presets: images
                .into_iter()
                .flatten()
                .map(|(_, path, metadata)| (path, FileFacts::from_metadata(metadata)))
                .collect(),
        }
    }
}

/// What to do after a look at the files.
#[derive(Debug, PartialEq)]
pub(crate) enum ConfigStep {
    LookAgain(Duration),
    /// A file changed, and all are quiet now. Read them, and pass the result to
    /// [`ConfigWatch::accepts`].
    Read,
}

/// Follows the configuration file and the presets with one cheap look per second.
#[derive(Debug, Default)]
pub(crate) struct ConfigWatch {
    /// The files whose settings, images or mistake the app shows.
    used: Option<WatchedFiles>,
    /// The files at the last look, if they are not in use yet.
    changed: Option<WatchedFiles>,
    /// Result of the last read that the next look must confirm.
    unconfirmed: Option<String>,
}

impl ConfigWatch {
    pub(crate) const LOOK_AGAIN: ConfigStep = ConfigStep::LookAgain(LOOK_INTERVAL);

    pub(crate) fn look_at(&mut self, files: WatchedFiles) -> ConfigStep {
        if self.used.as_ref() == Some(&files) {
            self.changed = None;
            self.unconfirmed = None;
            Self::LOOK_AGAIN
        } else if self.changed.as_ref() != Some(&files) {
            self.changed = Some(files);
            self.unconfirmed = None;
            ConfigStep::LookAgain(SETTLE_TIME)
        } else {
            ConfigStep::Read
        }
    }

    /// Whether the app can use the result of a read. Another program can be in
    /// the middle of a save, so a mistake or an empty file must be the same at
    /// the next look.
    pub(crate) fn accepts(&mut self, error: Option<&anyhow::Error>) -> bool {
        let mistake = error.map(|error| format!("{error:#}"));
        let empty = self
            .changed
            .as_ref()
            .is_some_and(|files| files.config.is_empty_file());
        if mistake.is_some() || empty {
            let result = mistake.as_deref().unwrap_or_default();
            if self.unconfirmed.as_deref() != Some(result) {
                self.unconfirmed = Some(result.to_owned());
                return false;
            }
        }
        // A lock or missing access can end without a change of the file, so
        // read it again at each look.
        if !error.is_some_and(is_unreadable) {
            self.used = self.changed.take();
            self.unconfirmed = None;
        }
        true
    }
}

fn is_unreadable(error: &anyhow::Error) -> bool {
    use std::io::ErrorKind::{InvalidData, NotFound};
    error
        .chain()
        .filter_map(|cause| cause.downcast_ref::<std::io::Error>())
        .any(|error| !matches!(error.kind(), InvalidData | NotFound))
}

#[cfg(test)]
mod tests;
