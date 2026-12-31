use std::fs;

use super::*;
use crate::config::tests::link_to_file;

struct Folder {
    folder: tempfile::TempDir,
    config: PathBuf,
    watch: ConfigWatch,
}

impl Folder {
    /// A folder whose configuration the app already uses.
    fn in_use() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let config = folder.path().join("config.toml");
        fs::write(&config, "# Office").unwrap();
        fs::create_dir(folder.path().join("art")).unwrap();
        let mut watch = Self {
            folder,
            config,
            watch: ConfigWatch::default(),
        };
        assert_eq!(watch.looks_until_read(), Some(2));
        watch.watch.mark_used();
        assert_eq!(watch.looks_until_read(), None);
        watch
    }

    fn look(&mut self) -> bool {
        let presets = self.folder.path().join("art");
        let files = WatchedFiles::look_at_files(&self.config, Some(&presets));
        self.watch.must_read(files)
    }

    fn looks_until_read(&mut self) -> Option<usize> {
        (1..10).find(|_| self.look())
    }
}

fn set_modified(path: &Path, time: SystemTime) {
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(time).unwrap();
}

#[test]
fn a_save_in_several_parts_is_read_once_when_it_is_complete() {
    let mut files = Folder::in_use();
    for part in ["", "# Stu", "# Studio"] {
        fs::write(&files.config, part).unwrap();
        assert!(!files.look(), "{part}");
    }
    assert!(files.look());
    files.watch.mark_used();
    assert_eq!(files.looks_until_read(), None);
}

#[test]
fn a_file_that_the_app_cannot_use_is_read_again_at_each_look() {
    let mut files = Folder::in_use();
    let away = files.config.with_extension("away");
    fs::rename(&files.config, &away).unwrap();
    // An editor can move the old file away for a moment.
    assert!(!files.look());
    assert!(files.look() && files.look());
    fs::rename(&away, &files.config).unwrap();
    assert_eq!(files.looks_until_read(), Some(2));
}

#[test]
fn a_replaced_file_and_a_changed_link_are_read() {
    let mut files = Folder::in_use();
    let time = fs::metadata(&files.config).unwrap().modified().unwrap();
    let new = files.config.with_extension("new");
    fs::write(&new, "# Studio").unwrap();
    if cfg!(unix) {
        // The same time and length as the old file.
        fs::write(&new, "# Attic!").unwrap();
        set_modified(&new, time);
    }
    fs::rename(&new, &files.config).unwrap();
    assert_eq!(files.looks_until_read(), Some(2));
    files.watch.mark_used();

    let target = files.config.with_extension("target");
    fs::rename(&files.config, &target).unwrap();
    if !link_to_file(&target, &files.config) {
        return;
    }
    // The same file as before, behind a link.
    assert_eq!(files.looks_until_read(), None);
    fs::write(&target, "# Behind a link").unwrap();
    assert_eq!(files.looks_until_read(), Some(2));
}

#[test]
fn only_images_with_the_name_of_a_preset_are_followed() {
    let mut files = Folder::in_use();
    let art = files.folder.path().join("art");
    fs::write(art.join("notes.txt"), "not a preset").unwrap();
    assert_eq!(files.looks_until_read(), None);
    let image = art.join("yolanda-kokomi.png");
    fs::write(&image, "first part").unwrap();
    assert_eq!(files.looks_until_read(), Some(2));
    files.watch.mark_used();
    fs::write(&image, "first part and the rest").unwrap();
    assert_eq!(files.looks_until_read(), Some(2));
    files.watch.mark_used();
    fs::remove_file(&image).unwrap();
    assert_eq!(files.looks_until_read(), Some(2));
}
