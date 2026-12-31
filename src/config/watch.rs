//! Decides when an edit of `config.toml` or a change in the presets folder is
//! ready to use.

use std::{
    collections::BTreeSet,
    fs::Metadata,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use crate::wallpaper::style_wallpaper_files;

/// Time between two looks at the files. An edit applies after two looks, so in
/// less than two seconds, and a shorter pause in a save does not show.
pub(crate) const LOOK_INTERVAL: Duration = Duration::from_millis(800);

/// Time of the last change, length and inode. This look does not open the file.
type FileFacts = (Option<SystemTime>, u64, u64);

fn facts(file: &Metadata) -> FileFacts {
    // Some tools give each file the same time. Another file has another inode.
    #[cfg(unix)]
    let inode = std::os::unix::fs::MetadataExt::ino(file);
    #[cfg(not(unix))]
    let inode = 0;
    (file.modified().ok(), file.len(), inode)
}

/// One look at the configuration file and at the images in the presets folder.
#[derive(Debug, PartialEq)]
pub(crate) struct WatchedFiles {
    /// `None` for a missing file. A link shows its target.
    config: Option<FileFacts>,
    presets: BTreeSet<(PathBuf, FileFacts)>,
}

impl WatchedFiles {
    pub(crate) fn look_at_files(config: &Path, presets: Option<&Path>) -> Self {
        let images = presets.and_then(|folder| style_wallpaper_files(folder).ok());
        let images = images.into_iter().flatten();
        Self {
            config: std::fs::metadata(config).ok().as_ref().map(facts),
            presets: images.map(|(_, path, file)| (path, facts(&file))).collect(),
        }
    }
}

/// Follows the configuration file and the presets with one cheap look per second.
#[derive(Debug, Default)]
pub(crate) struct ConfigWatch {
    last: Option<WatchedFiles>,
    /// The app uses what it read from the files of the last look.
    used: bool,
}

impl ConfigWatch {
    /// Whether the app must read the files now. A program can be in the middle
    /// of a save, so two looks in a row must show the same.
    pub(crate) fn must_read(&mut self, files: WatchedFiles) -> bool {
        let quiet = self.last.as_ref() == Some(&files);
        self.used &= quiet;
        self.last = Some(files);
        quiet && !self.used
    }

    /// Ends the reads until a file changes. A mistake does not end them, because
    /// a lock or missing access can end without a change of the file.
    pub(crate) fn mark_used(&mut self) {
        self.used = true;
    }
}

#[cfg(test)]
mod tests;
