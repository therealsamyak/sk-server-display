use std::{
    collections::HashSet,
    io::{self, Write as _},
    path::{Path, PathBuf},
};

use anyhow::{Context as _, ensure};

use super::StatusPlayback;

#[cfg(test)]
mod tests;

fn slideshow_profile_directory(path: &Path) -> anyhow::Result<PathBuf> {
    let mut directory = std::path::absolute(path).context("cannot resolve slideshow state path")?;
    ensure!(directory.pop(), "slideshow state has no parent directory");
    Ok(directory)
}

impl StatusPlayback {
    /// Load the saved collection, or use Favorites on first launch.
    pub fn load_status_playback(path: Option<&Path>) -> anyhow::Result<Self> {
        let Some(path) = path else {
            return Ok(Self::default());
        };
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error).context("cannot read slideshow state"),
        };
        let mut state: Self = toml::from_str(&text).context("invalid slideshow state")?;
        let directory = slideshow_profile_directory(path)?;
        for import in &mut state.imports {
            if import.path.is_relative() {
                import.path = directory.join(&import.path);
            }
        }
        state.validate_playback()?;
        Ok(state)
    }

    /// Save valid slideshow state in one atomic file replacement.
    pub fn save_status_playback(&self, path: &Path) -> anyhow::Result<()> {
        self.validate_playback()?;
        let directory = path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let mut state = self.clone();
        let profile_directory = slideshow_profile_directory(path)?;
        for import in &mut state.imports {
            if let Ok(relative) = import.path.strip_prefix(&profile_directory) {
                let components = relative
                    .components()
                    .map(|part| {
                        part.as_os_str()
                            .to_str()
                            .context("wallpaper path is not valid UTF-8")
                    })
                    .collect::<anyhow::Result<Vec<_>>>()?;
                import.path = PathBuf::from(components.join("/"));
            }
        }
        let contents =
            toml::to_string_pretty(&state).context("cannot serialize slideshow state")?;
        std::fs::create_dir_all(directory).context("cannot create slideshow state folder")?;
        let mut file = tempfile::NamedTempFile::new_in(directory)
            .context("cannot create temporary slideshow state file")?;
        file.write_all(contents.as_bytes())
            .context("cannot write slideshow state")?;
        file.as_file()
            .sync_all()
            .context("cannot sync slideshow state")?;
        file.persist(path)
            .context("cannot replace slideshow state")?;
        Ok(())
    }

    fn validate_playback(&self) -> anyhow::Result<()> {
        self.settings.validate()?;
        self.presence.validate_presence_settings()?;
        let mut ids = HashSet::new();
        for import in &self.imports {
            import.validate_import()?;
            ensure!(ids.insert(import.id), "duplicate imported wallpaper ID");
        }
        Ok(())
    }
}
