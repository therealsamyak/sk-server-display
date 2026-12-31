use std::{collections::HashSet, num::NonZeroU32, path::PathBuf};

use rand::{SeedableRng as _, rngs::StdRng};

use super::*;
use crate::{
    config::default_interval_minutes,
    wallpaper::{ImageId, PanelAppearance, PanelPlacement, StyleArrangement},
};

/// An empty folder and the configuration file that a save creates there.
fn temporary_config() -> (tempfile::TempDir, StatusConfigFile) {
    let directory = tempfile::tempdir().unwrap();
    let file = StatusConfigFile::at_default_path(directory.path().join("config.toml"));
    (directory, file)
}

/// Saves to this file always fail.
fn missing_config() -> StatusConfigFile {
    StatusConfigFile::new(Some("/nonexistent/config.toml".into()))
}

fn slides<const N: usize>(names: [&str; N]) -> [WallpaperId; N] {
    names.map(WallpaperId::from_text)
}

fn preset_files(ids: &[WallpaperId]) -> PresetFiles {
    let files = ids.iter().filter_map(|id| match id {
        WallpaperId::Preset(style) => Some((*style, PathBuf::from(id.wallpaper_key()))),
        WallpaperId::Imported(_) => None,
    });
    files.collect()
}

fn playing(choice: PlaylistChoice, favorites: &[WallpaperId]) -> StatusConfig {
    let mut config = StatusConfig::default();
    config.wallpapers.play = Some(choice);
    config.wallpapers.favorites = favorites.to_vec();
    config
}

fn photo(id: &str, path: PathBuf, placement: PanelPlacement) -> ImportedWallpaper {
    ImportedWallpaper {
        id: ImageId::new(id),
        name: Some("Test photo".into()),
        path,
        placement,
        appearance: PanelAppearance::Glass,
    }
}

fn replace_presets(carousel: &mut StatusCarousel, presets: Option<PresetFiles>) -> bool {
    carousel.replace_config(
        carousel.config.clone(),
        carousel.config_file.clone(),
        presets,
    )
}

#[test]
fn all_slideshow_shuffles_and_loops_the_preset_gallery() {
    let (_directory, mut file) = temporary_config();
    let gallery = slides(["cyrene-bow", "furina-deep", "yolanda-kokomi"]);
    let mut carousel = StatusCarousel::new(
        StatusConfig::default(),
        file.clone(),
        Some(preset_files(&gallery)),
    );
    carousel
        .play_status_playlist(&PlaylistChoice::All, None)
        .unwrap();
    let saved = file.load_status_config().unwrap();
    assert_eq!(saved, playing(PlaylistChoice::All, &[]));

    carousel.shuffle_all(&mut StdRng::seed_from_u64(42));
    carousel.select_first_slide();
    let playlist = carousel.playing_playlist().unwrap();
    assert_eq!(playlist.slide_duration().as_secs(), 60 * 60);
    let order = playlist.items.to_vec();
    assert_ne!(order, gallery);
    assert_eq!(HashSet::<_>::from_iter(order.clone()), gallery.into());
    assert_eq!(carousel.current, order[0]);
    for (forward, index) in [
        (true, 1),
        (true, 2),
        (true, 0),
        (false, 2),
        (false, 1),
        (false, 0),
    ] {
        carousel.step_slideshow(forward);
        assert_eq!(carousel.current, order[index]);
    }
}

#[test]
fn all_slideshow_tracks_the_presets_folder() {
    let [cyrene, furina] = slides(["cyrene-bow", "furina-deep"]);
    let config = playing(PlaylistChoice::All, &[]);
    let mut carousel = StatusCarousel::new(config, missing_config(), Some(preset_files(&[cyrene])));
    assert_eq!(carousel.current, cyrene);

    assert!(replace_presets(
        &mut carousel,
        Some(preset_files(&[cyrene, furina]))
    ));
    assert_eq!(carousel.current, cyrene);
    assert_eq!(carousel.adjacent_slide(true), Some(furina));

    assert!(replace_presets(&mut carousel, None));
    assert_eq!(carousel.current, WallpaperId::PLAIN);
    assert_eq!(carousel.adjacent_slide(true), None);
    assert!(carousel.playback_art_unavailable());
}

#[test]
fn a_refresh_tries_failed_art_again() {
    let ids = slides(["cyrene-bow"]);
    for play in [
        None,
        Some(PlaylistChoice::All),
        Some(PlaylistChoice::Favorites),
        Some(PlaylistChoice::Custom("Custom".into())),
    ] {
        let mut config = StatusConfig::default();
        config.wallpapers.show = play.is_none().then_some(ids[0]);
        config.wallpapers.play = play;
        config.wallpapers.favorites = ids.to_vec();
        config.wallpapers.slideshows.push(StatusPlaylist {
            name: "Custom".into(),
            items: ids.to_vec(),
            interval_minutes: default_interval_minutes(),
        });
        let mut carousel = StatusCarousel::new(config, missing_config(), Some(preset_files(&ids)));
        carousel.skip_failed_wallpaper(ids[0]);
        assert_eq!(carousel.current, WallpaperId::PLAIN);
        assert!(carousel.playback_art_unavailable());

        assert!(replace_presets(&mut carousel, Some(preset_files(&ids))));
        assert_eq!(carousel.current, ids[0]);
        assert!(!replace_presets(&mut carousel, Some(preset_files(&ids))));
    }
}

#[test]
fn preset_refresh_preserves_an_explicit_solid_slide() {
    let favorites = slides(["cyrene-bow", "plain"]);
    let config = playing(PlaylistChoice::Favorites, &favorites);
    let mut carousel = StatusCarousel::new(config, missing_config(), None);
    replace_presets(&mut carousel, Some(preset_files(&favorites)));
    assert_eq!(carousel.current, WallpaperId::PLAIN);
    assert!(!carousel.playback_art_unavailable());
}

#[test]
fn editing_the_running_slideshow_replaces_a_removed_slide() {
    let (_directory, file) = temporary_config();
    let [cyrene, furina] = slides(["cyrene-bow", "furina-deep"]);
    let config = playing(PlaylistChoice::Favorites, &[cyrene, furina]);
    let mut carousel = StatusCarousel::new(config, file, Some(preset_files(&[cyrene, furina])));
    let set_favorites = |carousel: &mut StatusCarousel, favorites: &[WallpaperId]| {
        carousel.change_wallpapers(&|wallpapers| {
            wallpapers.favorites = favorites.to_vec();
            Ok(())
        })
    };

    // A reorder keeps the current slide and its timer.
    let started = carousel.last_switch;
    set_favorites(&mut carousel, &[furina, cyrene]).unwrap();
    assert_eq!((carousel.current, carousel.last_switch), (cyrene, started));

    // A failed save changes nothing.
    let before = carousel.config.clone();
    let file = std::mem::replace(&mut carousel.config_file, missing_config());
    assert!(set_favorites(&mut carousel, &[]).is_err());
    assert_eq!((carousel.current, &carousel.config), (cyrene, &before));
    carousel.config_file = file;

    set_favorites(&mut carousel, &[furina]).unwrap();
    assert_eq!(carousel.current, furina);
    set_favorites(&mut carousel, &[]).unwrap();
    assert_eq!(carousel.current, WallpaperId::PLAIN);
}

#[test]
fn a_swipe_needs_the_next_the_previous_and_the_current_slide() {
    let ids = slides([
        "cyrene-bow",
        "furina-deep",
        "hills",
        "fu-xuan-stars",
        "yolanda-kokomi",
    ]);
    let [cyrene, furina, hills, fu_xuan, kokomi] = ids;
    let config = playing(PlaylistChoice::Favorites, &ids);
    let mut carousel = StatusCarousel::new(config, missing_config(), Some(preset_files(&ids)));
    let images =
        |carousel: &StatusCarousel| Vec::from_iter(carousel.transition_images().map(|(id, _)| id));
    assert_eq!(images(&carousel), [furina, kokomi, cyrene]);
    carousel.step_slideshow(true);
    carousel.skip_failed_wallpaper(hills);
    assert_eq!(images(&carousel), [fu_xuan, cyrene, furina]);
    carousel.skip_failed_wallpaper(fu_xuan);
    carousel.skip_failed_wallpaper(kokomi);
    assert_eq!(images(&carousel), [cyrene, furina]);
    carousel.config.wallpapers.play = None;
    assert!(images(&carousel).is_empty());
}

#[test]
fn playing_a_slideshow_saves_its_interval() {
    let (_directory, mut file) = temporary_config();
    let night = PlaylistChoice::Custom("Night".into());
    let mut config = StatusConfig::default();
    config.wallpapers.show = Some(slides(["cyrene-bow"])[0]);
    config.wallpapers.slideshows.push(StatusPlaylist {
        name: "Night".into(),
        items: vec![WallpaperId::PLAIN],
        interval_minutes: default_interval_minutes(),
    });
    file.change_status_config(&|saved| {
        *saved = config.clone();
        Ok(())
    })
    .unwrap();
    let mut carousel = StatusCarousel::new(config, file.clone(), None);
    let minutes = NonZeroU32::new(10_081);
    carousel.play_status_playlist(&night, minutes).unwrap();
    let playlist = carousel.playing_playlist().unwrap();
    assert_eq!(playlist.slide_duration().as_secs(), 604_860);
    let saved = file.load_status_config().unwrap();
    assert_eq!(saved, carousel.config);
    assert_eq!(saved.wallpapers.show, None);
    assert_eq!(saved.wallpapers.play, Some(night));
}

#[test]
fn imported_layout_stays_with_its_id_after_edit_and_restart() {
    let (directory, mut file) = temporary_config();
    let mut carousel = StatusCarousel::new(StatusConfig::default(), file.clone(), None);
    let path = directory.path().join("photo.jpg");
    let mut image = photo("photo", path.clone(), PanelPlacement::Left);
    let id = WallpaperId::Imported(image.id);
    carousel.show_wallpaper(id, Some(&image)).unwrap();
    image.placement = PanelPlacement::Right;
    image.appearance = PanelAppearance::Opaque;
    carousel.show_wallpaper(id, Some(&image)).unwrap();

    let restarted = StatusCarousel::new(file.load_status_config().unwrap(), file, None);
    assert_eq!(restarted.config, carousel.config);
    assert_eq!(restarted.config.wallpapers.images.len(), 1);
    assert_eq!(restarted.current, id);
    assert_eq!(restarted.wallpaper_path(id), Some(path.as_path()));
    let style = restarted.wallpaper_style(id);
    let StyleArrangement::Sides { left, right } = style.arrangement else {
        panic!("an image with panels at the right needs two areas");
    };
    assert!(left.groups.is_empty() && left.clock.is_some());
    assert!(right.groups.len() == 2 && right.clock.is_none());
    assert_eq!(style.palette.panel.1, 1.);
}

#[test]
fn an_import_does_not_replace_an_image_that_the_file_got_meanwhile() {
    let (directory, file) = temporary_config();
    let mut carousel = StatusCarousel::new(StatusConfig::default(), file, None);
    let text = "[[wallpapers.images]]\nid = \"photo\"\npath = \"mine.jpg\"\n";
    let path = directory.path().join("config.toml");
    std::fs::write(&path, text).unwrap();
    let image = photo("photo", "/tmp/new.jpg".into(), PanelPlacement::Left);
    let id = WallpaperId::Imported(image.id);
    let error = carousel.show_wallpaper(id, Some(&image)).unwrap_err();
    assert!(
        error.to_string().contains("already has an image"),
        "{error}"
    );
    assert_eq!(std::fs::read_to_string(path).unwrap(), text);
    assert!(carousel.config.wallpapers.images.is_empty());
}

#[test]
fn a_failed_image_stays_selected_and_a_saved_preview_brings_it_back() {
    let (_directory, file) = temporary_config();
    let mut carousel = StatusCarousel::new(StatusConfig::default(), file, None);
    let image = photo("missing", "/tmp/missing.jpg".into(), PanelPlacement::Split);
    let id = WallpaperId::Imported(image.id);
    carousel.show_wallpaper(id, Some(&image)).unwrap();
    carousel.skip_failed_wallpaper(id);
    assert_eq!(carousel.current, WallpaperId::PLAIN);
    assert!(carousel.playback_art_unavailable());
    assert_eq!(carousel.config.wallpapers.show, Some(id));

    assert!(carousel.wallpaper_preview_path(id).is_some());
    assert_eq!(carousel.wallpaper_path(id), None);
    let file = std::mem::replace(&mut carousel.config_file, missing_config());
    assert!(carousel.show_wallpaper(id, None).is_err());
    assert_eq!(carousel.wallpaper_path(id), None);
    carousel.config_file = file;
    carousel.show_wallpaper(id, None).unwrap();
    assert_eq!(carousel.current, id);
    assert!(carousel.wallpaper_path(id).is_some());

    // The solid background needs no key.
    carousel.show_wallpaper(WallpaperId::PLAIN, None).unwrap();
    assert_eq!(carousel.config.wallpapers.show, None);
}

#[test]
fn camera_sleep_stays_off_after_a_failed_save() {
    let (directory, mut file) = temporary_config();
    let path = directory.path().join("config.toml");
    std::fs::write(&path, "[camera_sleep]\nenabled = true\n").unwrap();
    let config = file.load_status_config().unwrap();
    let mut carousel = StatusCarousel::new(config.clone(), file.clone(), None);

    carousel.config_file = missing_config();
    let turn_off = |settings: &mut CameraSleepConfig| settings.enabled = false;
    assert!(carousel.change_camera_sleep(&turn_off).is_err());
    assert!(!carousel.config.camera_sleep.enabled);
    // A reload of the file does not turn the camera on again.
    carousel.replace_config(config, file.clone(), None);
    assert!(!carousel.config.camera_sleep.enabled);

    // The next save writes the choice.
    carousel
        .change_config(&|config| {
            config.power.keep_awake = true;
            Ok(())
        })
        .unwrap();
    let saved = file.load_status_config().unwrap();
    assert!(!saved.camera_sleep.enabled && saved.power.keep_awake);
    assert!(!carousel.camera_off_unsaved);
}

#[test]
fn a_reload_changes_the_wallpaper_only_if_its_settings_changed() {
    let [cyrene, furina] = slides(["cyrene-bow", "furina-deep"]);
    let presets = || Some(preset_files(&[cyrene, furina]));
    let mut config = playing(PlaylistChoice::Favorites, &[cyrene, furina]);
    let mut carousel = StatusCarousel::new(config.clone(), missing_config(), presets());
    carousel.step_slideshow(true);
    assert_eq!(carousel.current, furina);
    let mut reload = |config: &StatusConfig| {
        let changed = carousel.replace_config(config.clone(), missing_config(), presets());
        (changed, carousel.current)
    };

    config.power.keep_awake = true;
    assert_eq!(reload(&config), (false, furina));
    config.wallpapers.interval_minutes = NonZeroU32::MIN;
    assert_eq!(reload(&config), (true, furina));
    config.wallpapers.favorites = vec![cyrene];
    assert_eq!(reload(&config), (true, cyrene));
    config.wallpapers.play = None;
    config.wallpapers.show = Some(furina);
    assert_eq!(reload(&config), (true, furina));
    config.wallpapers.show = None;
    assert_eq!(reload(&config), (true, WallpaperId::PLAIN));
}
