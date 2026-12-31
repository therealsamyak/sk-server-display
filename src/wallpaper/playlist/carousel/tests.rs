use std::{
    collections::{HashMap, HashSet},
    num::NonZeroU32,
    path::PathBuf,
};

use rand::{SeedableRng as _, rngs::StdRng};

use super::super::{
    PlaylistChoice, StatusCarousel,
    StatusStyleName::{CyreneBow, FurinaDeep, Plain, YolandaKokomi},
    WallpaperId::{self, Imported, Preset},
};
use crate::{
    config::{
        CameraSleepConfig, ImportedWallpaper, StatusConfig, StatusConfigFile, StatusPlaylist,
        WallpapersConfig, default_interval_minutes,
    },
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

fn playing(choice: PlaylistChoice) -> StatusConfig {
    let mut config = StatusConfig::default();
    config.wallpapers.play = Some(choice);
    config
}

#[test]
fn all_slideshow_shuffles_and_loops_the_preset_gallery() {
    let (directory, mut file) = temporary_config();
    let gallery = [CyreneBow, FurinaDeep, YolandaKokomi, Plain];
    let presets = gallery
        .into_iter()
        .map(|style| (style, directory.path().join(style.style_name_text())))
        .collect();
    let mut carousel = StatusCarousel::new(StatusConfig::default(), file.clone(), Some(presets));
    carousel
        .play_status_playlist(&PlaylistChoice::All, None)
        .unwrap();
    assert_eq!(
        file.load_status_config().unwrap(),
        playing(PlaylistChoice::All)
    );

    carousel.refresh_all_playlist(&mut StdRng::seed_from_u64(42));
    carousel.select_first_available_slide();
    let playlist = carousel.playing_playlist().unwrap();
    let ordered = playlist.items;
    let expected = [Preset(YolandaKokomi), Preset(FurinaDeep), Preset(CyreneBow)];
    assert_eq!(
        ordered.iter().copied().collect::<HashSet<_>>(),
        HashSet::from(expected)
    );
    assert_ne!(ordered, &expected);
    assert_eq!(ordered.len(), expected.len());
    assert_eq!(playlist.slide_duration.as_secs(), 60 * 60);
    let order = playlist.items.to_vec();
    assert_eq!(carousel.current, order[0]);
    for forward in [order[1], order[2], order[0]] {
        carousel.step_slideshow(true);
        assert_eq!(carousel.current, forward);
    }
    for backward in [order[2], order[1], order[0]] {
        carousel.step_slideshow(false);
        assert_eq!(carousel.current, backward);
    }
}

#[test]
fn all_slideshow_tracks_preset_source_changes_after_restart() {
    let (directory, file) = temporary_config();
    let mut restarted = StatusCarousel::new(
        playing(PlaylistChoice::All),
        file,
        Some(HashMap::from([(
            CyreneBow,
            directory.path().join("cyrene.png"),
        )])),
    );
    assert_eq!(restarted.current, Preset(CyreneBow));

    assert!(restarted.replace_wallpaper_presets(Some(HashMap::from([
        (CyreneBow, directory.path().join("new/cyrene.png")),
        (FurinaDeep, directory.path().join("new/furina.png")),
    ]))));
    assert_eq!(restarted.current, Preset(CyreneBow));
    assert_eq!(restarted.adjacent_slide(true), Some(Preset(FurinaDeep)));

    assert!(restarted.replace_wallpaper_presets(None));
    assert_eq!(restarted.current, WallpaperId::PLAIN);
    assert_eq!(restarted.adjacent_slide(true), None);
    assert!(restarted.playback_art_unavailable());
}

#[test]
fn all_slideshow_skips_lost_art_and_retries_when_refreshed() {
    let directory = tempfile::tempdir().unwrap();
    let presets = HashMap::from([
        (CyreneBow, directory.path().join("cyrene.png")),
        (FurinaDeep, directory.path().join("missing.png")),
    ]);
    let mut carousel = StatusCarousel::new(
        playing(PlaylistChoice::All),
        missing_config(),
        Some(presets.clone()),
    );

    carousel.skip_failed_wallpaper(Preset(FurinaDeep));
    assert_eq!(carousel.current, Preset(CyreneBow));
    assert_eq!(carousel.adjacent_slide(false), Some(Preset(CyreneBow)));

    assert!(carousel.replace_wallpaper_presets(Some(presets)));
    assert_eq!(carousel.current, Preset(CyreneBow));
    assert_eq!(carousel.adjacent_slide(false), Some(Preset(FurinaDeep)));
}

#[test]
fn refresh_retries_failed_presets_in_fixed_and_saved_slideshows() {
    let preset = Preset(CyreneBow);
    let presets = HashMap::from([(CyreneBow, PathBuf::from("cyrene-bow.png"))]);
    let list = StatusPlaylist {
        name: "Custom".into(),
        items: vec![preset],
        interval_minutes: default_interval_minutes(),
    };
    for play in [
        None,
        Some(PlaylistChoice::Favorites),
        Some(PlaylistChoice::Custom(list.name.clone())),
    ] {
        let mut config = StatusConfig::default();
        config.wallpapers.show = play.is_none().then_some(preset);
        config.wallpapers.play = play;
        config.wallpapers.favorites.push(preset);
        config.wallpapers.slideshows.push(list.clone());
        let mut carousel = StatusCarousel::new(config, missing_config(), Some(presets.clone()));
        carousel.skip_failed_wallpaper(preset);
        assert_eq!(carousel.current, WallpaperId::PLAIN);

        assert!(carousel.replace_wallpaper_presets(Some(presets.clone())));
        assert_eq!(carousel.current, preset);
    }
}

#[test]
fn preset_refresh_preserves_an_explicit_solid_slide() {
    let mut config = playing(PlaylistChoice::Favorites);
    config.wallpapers.favorites = vec![Preset(CyreneBow), WallpaperId::PLAIN];
    let mut carousel = StatusCarousel::new(config, missing_config(), None);
    carousel.replace_wallpaper_presets(Some(HashMap::from([(CyreneBow, "art.png".into())])));
    assert_eq!(carousel.current, WallpaperId::PLAIN);
}

#[test]
fn editing_the_running_slideshow_replaces_a_removed_slide() {
    let (_directory, file) = temporary_config();
    let presets = HashMap::from([
        (CyreneBow, PathBuf::from("cyrene.png")),
        (FurinaDeep, PathBuf::from("furina.png")),
    ]);
    let mut config = playing(PlaylistChoice::Favorites);
    config.wallpapers.favorites = vec![Preset(CyreneBow), Preset(FurinaDeep)];
    let mut carousel = StatusCarousel::new(config, file, Some(presets));

    // A reorder keeps the current slide and its timer.
    let started = carousel.last_switch;
    carousel
        .change_wallpapers(&|wallpapers| {
            wallpapers.favorites = vec![Preset(FurinaDeep), Preset(CyreneBow)];
            Ok(())
        })
        .unwrap();
    assert_eq!(carousel.current, Preset(CyreneBow));
    assert_eq!(carousel.last_switch, started);

    // A failed save changes nothing.
    let clear = |wallpapers: &mut WallpapersConfig| {
        wallpapers.favorites.clear();
        Ok(())
    };
    let before = carousel.config.clone();
    let file = std::mem::replace(&mut carousel.config_file, missing_config());
    assert!(carousel.change_wallpapers(&clear).is_err());
    assert_eq!(carousel.current, Preset(CyreneBow));
    assert_eq!(carousel.config, before);
    carousel.config_file = file;

    carousel
        .change_wallpapers(&|wallpapers| {
            wallpapers.favorites = vec![Preset(FurinaDeep)];
            Ok(())
        })
        .unwrap();
    assert_eq!(carousel.current, Preset(FurinaDeep));
    carousel.change_wallpapers(&clear).unwrap();
    assert_eq!(carousel.current, WallpaperId::PLAIN);
}

#[test]
fn transition_cache_follows_available_neighbors_in_large_and_short_lists() {
    use crate::wallpaper::StatusStyleName::{FuXuanStars, Hills};
    let names = [CyreneBow, FurinaDeep, Hills, FuXuanStars, YolandaKokomi];
    let presets = names
        .into_iter()
        .map(|style| (style, PathBuf::from(style.style_name_text())))
        .collect();
    let mut config = playing(PlaylistChoice::Favorites);
    config.wallpapers.favorites = names.map(Preset).to_vec();
    let mut carousel = StatusCarousel::new(config, missing_config(), Some(presets));
    let cached = |c: &StatusCarousel| c.transition_images().map(|(id, _)| id).collect::<Vec<_>>();
    assert_eq!(
        cached(&carousel),
        [Preset(FurinaDeep), Preset(YolandaKokomi), Preset(CyreneBow)]
    );
    carousel.step_slideshow(true);
    carousel.skip_failed_wallpaper(Preset(Hills));
    assert_eq!(
        cached(&carousel),
        [Preset(FuXuanStars), Preset(CyreneBow), Preset(FurinaDeep)]
    );
    carousel.skip_failed_wallpaper(Preset(FuXuanStars));
    carousel.skip_failed_wallpaper(Preset(YolandaKokomi));
    assert_eq!(cached(&carousel), [Preset(CyreneBow), Preset(FurinaDeep)]);
    carousel.config.wallpapers.play = None;
    assert!(cached(&carousel).is_empty());
}

#[test]
fn playing_a_slideshow_saves_its_interval() {
    let (_directory, mut file) = temporary_config();
    let night = PlaylistChoice::Custom("Night".into());
    let mut config = StatusConfig::default();
    config.wallpapers.show = Some(Preset(CyreneBow));
    config.wallpapers.slideshows.push(StatusPlaylist {
        items: vec![WallpaperId::PLAIN],
        ..StatusPlaylist::empty_playlist("Night")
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
    assert_eq!(playlist.slide_duration.as_secs(), 604_860);
    let saved = file.load_status_config().unwrap();
    assert_eq!(saved, carousel.config);
    assert_eq!(saved.wallpapers.show, None);
    assert_eq!(saved.wallpapers.play, Some(night));
}

fn imported_image(id: &str, path: PathBuf, placement: PanelPlacement) -> ImportedWallpaper {
    ImportedWallpaper {
        id: ImageId::new(id),
        name: Some("Test photo".into()),
        path,
        placement,
        appearance: PanelAppearance::Glass,
    }
}

#[test]
fn imported_layout_stays_with_its_id_after_edit_and_restart() {
    let (directory, mut file) = temporary_config();
    let mut carousel = StatusCarousel::new(StatusConfig::default(), file.clone(), None);
    let path = directory.path().join("photo.jpg");
    let mut image = imported_image("photo", path.clone(), PanelPlacement::Left);
    let id = Imported(image.id);
    carousel.apply_imported_wallpaper(image.clone()).unwrap();
    carousel
        .change_wallpapers(&|wallpapers| {
            wallpapers.favorites.push(id);
            Ok(())
        })
        .unwrap();
    image.placement = PanelPlacement::Right;
    image.appearance = PanelAppearance::Opaque;
    carousel.apply_imported_wallpaper(image).unwrap();

    let restarted = StatusCarousel::new(file.load_status_config().unwrap(), file, None);
    assert_eq!(restarted.config, carousel.config);
    assert_eq!(restarted.config.wallpapers.images.len(), 1);
    assert_eq!(restarted.config.wallpapers.favorites, [id]);
    assert_eq!(restarted.current, id);
    assert_eq!(restarted.wallpaper_path(id), Some(path.as_path()));
    let style = restarted.wallpaper_style(id);
    assert!(
        matches!(style.arrangement, StyleArrangement::Sides { left, right } if left.groups.is_empty() && left.clock.is_some() && right.groups.len() == 2 && right.clock.is_none())
    );
    assert!(style.palette.panel.1 >= 0.99);
}

#[test]
fn an_import_does_not_replace_an_image_that_the_file_got_meanwhile() {
    let (directory, file) = temporary_config();
    let mut carousel = StatusCarousel::new(StatusConfig::default(), file, None);
    let text = "[[wallpapers.images]]\nid = \"photo\"\npath = \"mine.jpg\"\n";
    let path = directory.path().join("config.toml");
    std::fs::write(&path, text).unwrap();
    let image = imported_image("photo", "/tmp/new.jpg".into(), PanelPlacement::Left);
    let error = carousel.apply_imported_wallpaper(image).unwrap_err();
    assert!(
        error.to_string().contains("already has an image"),
        "{error}"
    );
    assert_eq!(std::fs::read_to_string(path).unwrap(), text);
    assert!(carousel.config.wallpapers.images.is_empty());
}

#[test]
fn failed_import_yields_solid_background_and_preserves_saved_selection() {
    let (directory, file) = temporary_config();
    let mut carousel = StatusCarousel::new(StatusConfig::default(), file, None);
    let path = directory.path().join("missing.jpg");
    let image = imported_image("missing", path, PanelPlacement::Split);
    let id = Imported(image.id);
    carousel.apply_imported_wallpaper(image).unwrap();

    carousel.skip_failed_wallpaper(id);

    assert_eq!(carousel.current, WallpaperId::PLAIN);
    assert!(carousel.playback_art_unavailable());
    assert_eq!(carousel.config.wallpapers.show, Some(id));

    // The user previews it again. Automatic rotation still skips it until the
    // preview is saved.
    assert!(carousel.wallpaper_preview_path(id).is_some());
    assert_eq!(carousel.wallpaper_path(id), None);
    let file = std::mem::replace(&mut carousel.config_file, missing_config());
    assert!(carousel.apply_saved_wallpaper(id).is_err());
    assert_eq!(carousel.wallpaper_path(id), None);
    carousel.config_file = file;
    carousel.apply_saved_wallpaper(id).unwrap();
    assert_eq!(carousel.current, id);
    assert!(carousel.wallpaper_path(id).is_some());

    // The solid background needs no key.
    carousel.apply_saved_wallpaper(WallpaperId::PLAIN).unwrap();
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
    assert!(!carousel.camera_off_unsaved());
}

#[test]
fn a_reload_changes_the_wallpaper_only_if_its_settings_changed() {
    let presets = HashMap::from([
        (CyreneBow, PathBuf::from("cyrene.png")),
        (FurinaDeep, PathBuf::from("furina.png")),
    ]);
    let mut config = playing(PlaylistChoice::Favorites);
    config.wallpapers.favorites = vec![Preset(CyreneBow), Preset(FurinaDeep)];
    let mut carousel = StatusCarousel::new(config.clone(), missing_config(), Some(presets.clone()));
    carousel.step_slideshow(true);
    assert_eq!(carousel.current, Preset(FurinaDeep));
    let mut reload = |config: &StatusConfig| {
        let changed =
            carousel.replace_config(config.clone(), missing_config(), Some(presets.clone()));
        (changed, carousel.current)
    };

    config.power.keep_awake = true;
    assert_eq!(reload(&config), (false, Preset(FurinaDeep)));
    config.wallpapers.interval_minutes = NonZeroU32::MIN;
    assert_eq!(reload(&config), (true, Preset(FurinaDeep)));
    config.wallpapers.favorites = vec![Preset(CyreneBow)];
    assert_eq!(reload(&config), (true, Preset(CyreneBow)));
    config.wallpapers.play = None;
    config.wallpapers.show = Some(Preset(FurinaDeep));
    assert_eq!(reload(&config), (true, Preset(FurinaDeep)));
    config.wallpapers.show = None;
    assert_eq!(reload(&config), (true, WallpaperId::PLAIN));
}
