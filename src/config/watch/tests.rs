use std::{
    fs,
    path::{Path, PathBuf},
};

use super::*;
use crate::{
    config::{ConfigNotice, StatusConfig, StatusConfigFile, tests::link_to_file},
    wallpaper::{StatusCarousel, WallpaperId, find_style_wallpapers},
};

const HOST: &str = "[[host]]\nname = 'Office'\nsource = 'local'\n";

/// A dashboard without a window: the settings in use, and what it did.
struct Dashboard {
    _folder: tempfile::TempDir,
    path: PathBuf,
    carousel: StatusCarousel,
    watch: ConfigWatch,
    reads: usize,
    applied: usize,
    notices: Vec<ConfigNotice>,
}

impl Dashboard {
    fn start(text: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("config.toml");
        fs::write(&path, text).unwrap();
        // Two writes at the same moment can get the same time. The app reads a
        // file only after it is quiet, so the first file is older.
        set_modified(&path, SystemTime::now() - Duration::from_secs(60));
        let mut file = StatusConfigFile::at_default_path(path.clone());
        let config = file.load_status_config().unwrap();
        let presets = config.wallpapers.presets.as_deref();
        let presets = presets.map(find_style_wallpapers);
        let mut dashboard = Self {
            _folder: folder,
            path,
            carousel: StatusCarousel::new(config, file, presets),
            watch: ConfigWatch::default(),
            reads: 0,
            applied: 0,
            notices: Vec::new(),
        };
        dashboard.look_for(4);
        assert_eq!((dashboard.reads, dashboard.applied), (1, 0));
        dashboard.reads = 0;
        dashboard
    }

    fn look_at_files(&self) -> WatchedFiles {
        let presets = self.carousel.config.wallpapers.presets.as_deref();
        WatchedFiles::look_at_files(&self.path, presets)
    }

    /// One look, as the app does it.
    fn look(&mut self) {
        if self.watch.look_at(self.look_at_files()) != ConfigStep::Read {
            return;
        }
        self.reads += 1;
        let mut file = self.carousel.config_file.clone();
        let result = file.load_status_config();
        if !self.watch.accepts(result.as_ref().err()) {
            return;
        }
        let notice = match result {
            Ok(config) => {
                let presets = config.wallpapers.presets.as_deref();
                let presets = presets.map(find_style_wallpapers);
                if config != self.carousel.config {
                    self.applied += 1;
                    self.carousel.replace_config(config, file, presets);
                } else if self.carousel.replace_wallpaper_presets(presets) {
                    self.applied += 1;
                }
                None
            }
            Err(error) => Some(ConfigNotice::from_error(&error)),
        };
        if notice != self.carousel.config_notice {
            self.notices.extend(notice.clone());
            self.carousel.config_notice = notice;
        }
    }

    fn look_for(&mut self, looks: usize) {
        for _ in 0..looks {
            self.look();
        }
    }

    fn host(&self) -> &str {
        &self.carousel.config.hosts.as_ref().unwrap()[0].name
    }

    fn save_keep_awake(&mut self) -> anyhow::Result<()> {
        self.carousel.change_config(&|config| {
            config.power.keep_awake = true;
            Ok(())
        })
    }
}

fn set_modified(path: &Path, time: SystemTime) {
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(time).unwrap();
}

fn edit(path: &Path, old: &str, new: &str) {
    let text = fs::read_to_string(path).unwrap();
    assert!(text.contains(old));
    fs::write(path, text.replace(old, new)).unwrap();
}

#[test]
fn a_quiet_file_is_never_read_again() {
    let mut dashboard = Dashboard::start(HOST);
    dashboard.look_for(100);
    assert_eq!(dashboard.reads, 0);
}

#[test]
fn an_edit_applies_once_after_it_settled() {
    let mut dashboard = Dashboard::start(HOST);
    edit(&dashboard.path, "Office", "Studio");
    let files = dashboard.look_at_files();
    let step = dashboard.watch.look_at(files);
    assert_eq!(step, ConfigStep::LookAgain(SETTLE_TIME));
    dashboard.look();
    assert_eq!((dashboard.host(), dashboard.applied), ("Studio", 1));
    dashboard.look_for(10);
    assert_eq!((dashboard.reads, dashboard.applied), (1, 1));
}

#[test]
fn several_saves_in_a_row_apply_as_one() {
    let mut dashboard = Dashboard::start(HOST);
    for name in ["Studio 1", "Studio 22", "Studio 333"] {
        fs::write(&dashboard.path, HOST.replace("Office", name)).unwrap();
        dashboard.look();
    }
    assert_eq!(dashboard.reads, 0);
    dashboard.look_for(3);
    assert_eq!((dashboard.host(), dashboard.applied), ("Studio 333", 1));
}

#[test]
fn a_replaced_file_applies_even_with_the_same_time_and_length() {
    let mut dashboard = Dashboard::start(HOST);
    let time = fs::metadata(&dashboard.path).unwrap().modified().unwrap();
    let new = dashboard.path.with_extension("new");
    fs::write(&new, HOST.replace("Office", "Studio")).unwrap();
    if cfg!(unix) {
        set_modified(&new, time);
    }
    fs::rename(&new, &dashboard.path).unwrap();
    dashboard.look_for(2);
    assert_eq!((dashboard.host(), dashboard.applied), ("Studio", 1));
}

#[test]
fn a_half_written_file_changes_nothing() {
    let mut dashboard = Dashboard::start(HOST);
    // The program emptied the file, or wrote only a part of a line.
    for part in ["", "[[host]]\nname = 'Stu"] {
        fs::write(&dashboard.path, part).unwrap();
        dashboard.look_for(2);
        assert_eq!(dashboard.reads, 1);
        fs::write(&dashboard.path, HOST.replace("Office", "Studio")).unwrap();
        dashboard.look_for(5);
        assert_eq!((dashboard.host(), dashboard.applied), ("Studio", 1));
        assert!(dashboard.notices.is_empty());
        dashboard = Dashboard::start(HOST);
    }
}

#[test]
fn a_file_that_stays_empty_means_the_defaults() {
    let mut dashboard = Dashboard::start(HOST);
    fs::write(&dashboard.path, "").unwrap();
    dashboard.look_for(3);
    assert_eq!(dashboard.carousel.config, StatusConfig::default());
}

#[test]
fn a_briefly_missing_file_changes_nothing() {
    let mut dashboard = Dashboard::start(HOST);
    let away = dashboard.path.with_extension("away");
    fs::rename(&dashboard.path, &away).unwrap();
    dashboard.look_for(2);
    fs::rename(&away, &dashboard.path).unwrap();
    dashboard.look_for(5);
    assert!(dashboard.notices.is_empty());
    assert_eq!(dashboard.applied, 0);
}

#[test]
fn a_deleted_file_keeps_the_settings_until_it_is_back() {
    let mut dashboard = Dashboard::start(HOST);
    fs::remove_file(&dashboard.path).unwrap();
    dashboard.look_for(20);
    assert_eq!(dashboard.notices.len(), 1);
    assert_eq!(
        dashboard.notices[0].title,
        "The configuration file is missing"
    );
    assert_eq!(dashboard.host(), "Office");
    fs::write(&dashboard.path, HOST.replace("Office", "Studio")).unwrap();
    dashboard.look_for(2);
    assert_eq!(dashboard.carousel.config_notice, None);
    assert_eq!(dashboard.host(), "Studio");
}

#[test]
fn the_same_mistake_shows_once_and_goes_away() {
    let mut dashboard = Dashboard::start(HOST);
    let wrong = format!("{HOST}[power]\nkeep_awake = 'hunter2'\n");
    fs::write(&dashboard.path, &wrong).unwrap();
    dashboard.look_for(20);
    // Another save with the same mistake.
    fs::write(&dashboard.path, format!("{wrong}# later\n")).unwrap();
    dashboard.look_for(20);
    let [notice] = dashboard.notices.as_slice() else {
        panic!("{:?}", dashboard.notices);
    };
    assert_eq!(notice.title, "Mistake in the configuration file");
    assert_eq!(
        notice.detail,
        "Line 5, power.keep_awake: invalid type: string, expected true or false"
    );
    assert_eq!((dashboard.host(), dashboard.applied), ("Office", 0));

    fs::write(&dashboard.path, format!("{wrong}[window]\nscreen = 1\n")).unwrap();
    dashboard.look_for(5);
    assert_eq!(
        dashboard.notices[1].title,
        "2 mistakes in the configuration file"
    );
    fs::write(&dashboard.path, HOST).unwrap();
    dashboard.look_for(2);
    assert_eq!(dashboard.carousel.config_notice, None);
}

#[test]
fn a_save_by_the_app_applies_nothing_again() {
    let mut dashboard = Dashboard::start(HOST);
    dashboard.save_keep_awake().unwrap();
    dashboard.look_for(20);
    assert_eq!((dashboard.reads, dashboard.applied), (1, 0));
    assert!(dashboard.notices.is_empty());
}

#[test]
fn an_edit_and_a_choice_in_settings_both_stay() {
    // The edit comes before the choice, and then after it.
    for edit_first in [true, false] {
        let mut dashboard = Dashboard::start(HOST);
        let path = dashboard.path.clone();
        if edit_first {
            edit(&path, "Office", "Studio");
        }
        dashboard.save_keep_awake().unwrap();
        if !edit_first {
            edit(&path, "Office", "Studio");
        }
        assert_eq!(dashboard.host(), "Office");
        dashboard.look_for(3);
        assert_eq!(dashboard.host(), "Studio");
        assert!(dashboard.carousel.config.power.keep_awake);
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("Studio") && text.contains("keep_awake = true"));
    }
}

#[test]
fn an_edit_behind_a_link_applies() {
    let mut dashboard = Dashboard::start(HOST);
    let target = dashboard.path.with_extension("target");
    fs::rename(&dashboard.path, &target).unwrap();
    if !link_to_file(&target, &dashboard.path) {
        return;
    }
    dashboard.look_for(3);
    assert_eq!(dashboard.applied, 0);
    edit(&target, "Office", "Studio");
    dashboard.look_for(2);
    assert_eq!(dashboard.host(), "Studio");
    // The link points to another file.
    let other = dashboard.path.with_extension("other");
    fs::write(&other, HOST.replace("Office", "Attic")).unwrap();
    fs::remove_file(&dashboard.path).unwrap();
    assert!(link_to_file(&other, &dashboard.path));
    dashboard.look_for(2);
    assert_eq!(dashboard.host(), "Attic");
}

/// Stops all reads of the file until the result drops.
#[cfg(unix)]
fn block_reads(path: &Path) -> impl Drop + use<> {
    use std::os::unix::fs::PermissionsExt as _;

    struct Blocked(PathBuf);
    impl Drop for Blocked {
        fn drop(&mut self) {
            fs::set_permissions(&self.0, fs::Permissions::from_mode(0o600)).unwrap();
        }
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
    Blocked(path.to_owned())
}

/// Stops all reads of the file until the result drops, as a lock of another program does.
#[cfg(windows)]
fn block_reads(path: &Path) -> fs::File {
    use std::os::windows::fs::OpenOptionsExt as _;

    fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(path)
        .unwrap()
}

#[test]
fn a_file_is_read_again_after_its_access_is_repaired() {
    let mut dashboard = Dashboard::start(HOST);
    fs::write(&dashboard.path, HOST.replace("Office", "Workshop")).unwrap();
    let blocked = block_reads(&dashboard.path);
    if fs::read(&dashboard.path).is_ok() {
        return; // The root user can read every file.
    }
    dashboard.look_for(6);
    assert_eq!((dashboard.applied, dashboard.notices.len()), (0, 1));
    drop(blocked);
    dashboard.look_for(2);
    assert_eq!(dashboard.applied, 1);
    dashboard.reads = 0;
    dashboard.look_for(4);
    assert_eq!(dashboard.reads, 0);
}

#[test]
fn images_in_the_presets_folder_apply_without_an_edit_of_the_file() {
    let mut dashboard = Dashboard::start(&format!("{HOST}[wallpapers]\npresets = 'art'\n"));
    let folder = dashboard.path.with_file_name("art");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("notes.txt"), "not a preset").unwrap();
    dashboard.look_for(4);
    assert_eq!(dashboard.reads, 0);

    let image = folder.join("yolanda-kokomi.png");
    let style = WallpaperId::Preset(
        crate::wallpaper::StatusStyleName::status_style_from_text("yolanda-kokomi").unwrap(),
    );
    fs::write(&image, "first part").unwrap();
    dashboard.look_for(4);
    assert_eq!((dashboard.reads, dashboard.applied), (1, 1));
    assert_eq!(dashboard.carousel.wallpaper_path(style), Some(&*image));

    // The app could not decode the first part. The rest of the copy brings it back.
    dashboard.carousel.skip_failed_wallpaper(style);
    assert_eq!(dashboard.carousel.wallpaper_path(style), None);
    fs::write(&image, "first part and the rest").unwrap();
    dashboard.look_for(4);
    assert_eq!((dashboard.reads, dashboard.applied), (2, 2));
    assert_eq!(dashboard.carousel.wallpaper_path(style), Some(&*image));

    fs::remove_file(&image).unwrap();
    dashboard.look_for(10);
    assert_eq!((dashboard.reads, dashboard.applied), (3, 3));
    assert_eq!(dashboard.carousel.wallpaper_path(style), None);
}
