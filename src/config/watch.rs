//! Decides when an edit of `config.toml` by another program is ready to use.

use std::{
    path::Path,
    time::{Duration, SystemTime},
};

/// Time between two looks at the file.
const LOOK_INTERVAL: Duration = Duration::from_secs(1);
/// Time without a change before the app reads a changed file.
const SETTLE_TIME: Duration = Duration::from_millis(250);

/// What one look at the file shows, without a read. A link shows its target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum FileFacts {
    Missing,
    File {
        modified: Option<SystemTime>,
        length: u64,
        /// Another file with the same name has another number. 0 on Windows.
        inode: u64,
    },
}

impl FileFacts {
    pub(crate) fn of(path: &Path) -> Self {
        let Ok(file) = std::fs::metadata(path) else {
            return Self::Missing;
        };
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

/// What to do after a look at the file.
#[derive(Debug, PartialEq)]
pub(crate) enum ConfigStep {
    LookAgain(Duration),
    /// The file changed and is quiet now. Read it, and pass the result to
    /// [`ConfigWatch::accepts`].
    Read,
}

/// Follows the configuration file with one cheap look per second.
#[derive(Debug, Default)]
pub(crate) struct ConfigWatch {
    /// The file whose settings or mistake the app shows.
    used: Option<FileFacts>,
    /// The file at the last look, if it is not in use yet.
    changed: Option<FileFacts>,
    /// Result of the last read that the next look must confirm.
    unconfirmed: Option<String>,
}

impl ConfigWatch {
    pub(crate) const LOOK_AGAIN: ConfigStep = ConfigStep::LookAgain(LOOK_INTERVAL);

    pub(crate) fn look_at(&mut self, file: FileFacts) -> ConfigStep {
        if self.used == Some(file) {
            self.changed = None;
            self.unconfirmed = None;
            Self::LOOK_AGAIN
        } else if self.changed != Some(file) {
            self.changed = Some(file);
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
        let empty = self.changed.is_some_and(FileFacts::is_empty_file);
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
