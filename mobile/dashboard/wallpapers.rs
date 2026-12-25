use crate::{report_error, shared::slide_order::adjacent_slide};
use std::{
    fs,
    io::ErrorKind,
    path::PathBuf,
    time::{Duration, Instant},
};

const ROTATION: Duration = Duration::from_secs(15 * 60);

pub(super) struct Wallpapers {
    files: PathBuf,
    pub(super) portraits: Vec<PathBuf>,
    pub(super) current: usize,
    pub(super) rotate: bool,
    changed: Instant,
    pub(super) save_failed: bool,
}

impl Wallpapers {
    pub(super) fn load(files: PathBuf) -> Self {
        let mut portraits = Vec::new();
        match fs::read_dir(files.join("portraits")) {
            Ok(entries) => {
                for entry in entries {
                    match entry {
                        Ok(entry) => {
                            let path = entry.path();
                            if path.extension().is_some_and(|ext| ext == "jpg") && path.is_file() {
                                portraits.push(path);
                            }
                        }
                        Err(error) => {
                            report_error(format_args!("Cannot read a portrait entry: {error}"))
                        }
                    }
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => {
                report_error(format_args!("Cannot read the portraits directory: {error}"))
            }
        }
        portraits.sort();
        let saved = fs::read_to_string(files.join("display"))
            .inspect_err(|error| {
                if error.kind() != ErrorKind::NotFound {
                    report_error(format_args!("Cannot read wallpaper preferences: {error}"));
                }
            })
            .unwrap_or_default();
        let mut lines = saved.lines();
        let current = lines
            .next()
            .and_then(|name| {
                portraits
                    .iter()
                    .position(|p| p.file_name().is_some_and(|f| f == name))
            })
            .unwrap_or(0);
        let rotate = lines.next() == Some("rotate") && portraits.len() > 1;
        Self {
            files,
            portraits,
            current,
            rotate,
            changed: Instant::now(),
            save_failed: false,
        }
    }

    pub(super) fn rotation_due(&self) -> bool {
        self.rotate && self.changed.elapsed() >= ROTATION
    }

    pub(super) fn select(&mut self, index: usize) {
        self.current = index;
        self.save();
    }

    pub(super) fn toggle_rotation(&mut self) {
        self.rotate = !self.rotate;
        self.save();
    }

    fn save(&mut self) {
        self.changed = Instant::now();
        if let Some(name) = self
            .portraits
            .get(self.current)
            .and_then(|path| path.file_name())
        {
            let mode = if self.rotate { "rotate" } else { "fixed" };
            let temp = self.files.join("display.tmp");
            self.save_failed = fs::write(&temp, format!("{}\n{mode}", name.to_string_lossy()))
                .and_then(|_| fs::rename(temp, self.files.join("display")))
                .inspect_err(|error| {
                    report_error(format_args!("Cannot save wallpaper preferences: {error}"))
                })
                .is_err();
        }
    }

    pub(super) fn advance(&mut self) {
        if let Some(next) = adjacent_slide(self.portraits.len(), Some(self.current), true, |i| {
            self.portraits[i].is_file()
        }) {
            self.select(next);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_and_rotation_survive_reloading_and_missing_portraits() {
        let root = std::env::temp_dir().join(format!("status-portraits-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let portraits = root.join("portraits");
        fs::create_dir(&portraits).unwrap();
        fs::create_dir(portraits.join("0.jpg")).unwrap();
        for name in ["b.jpg", "a.jpg", "other.txt"] {
            fs::write(portraits.join(name), []).unwrap();
        }

        let mut gallery = Wallpapers::load(root.clone());
        assert_eq!(gallery.portraits.len(), 2);
        gallery.select(1);
        gallery.toggle_rotation();
        assert!(!gallery.save_failed);
        assert_eq!(
            fs::read_to_string(root.join("display")).unwrap(),
            "b.jpg\nrotate"
        );
        let mut gallery = Wallpapers::load(root.clone());
        assert_eq!(gallery.current, 1);
        assert!(gallery.rotate);
        assert!(!gallery.rotation_due());
        gallery.advance();
        assert_eq!(gallery.current, 0);
        assert_eq!(
            fs::read_to_string(root.join("display")).unwrap(),
            "a.jpg\nrotate"
        );
        fs::remove_file(portraits.join("a.jpg")).unwrap();
        let gallery = Wallpapers::load(root.clone());
        assert_eq!(gallery.portraits[gallery.current], portraits.join("b.jpg"));
        assert!(!gallery.rotate);
        fs::remove_dir_all(root).unwrap();
    }
}
