use std::{num::NonZeroU32, time::Duration};

use super::super::{
    ImportedWallpaper, PlaylistChoice, PresenceSettings, StatusCarousel, StatusPlayback,
    StatusPlaybackMode, StatusPlaylist,
    StatusStyleName::{CyreneBow, YolandaKokomi},
    WallpaperId::{self, Preset},
    temporary_playlist_state,
};

#[test]
fn advanced_settings_persist_and_default_to_off() {
    let (_directory, path) = temporary_playlist_state();
    // A 0.2.2 state file has no presence table and no app icon setting.
    let mut older = toml::to_string_pretty(&StatusPlayback::default()).unwrap();
    older = older
        .split("[presence]")
        .next()
        .unwrap()
        .trim_end()
        .replace("hide_app_icon = false\n", "");
    assert!(!older.contains("presence"));
    assert!(!older.contains("hide_app_icon"));
    std::fs::write(&path, older).unwrap();
    let mut state = StatusPlayback::load_status_playback(Some(&path)).unwrap();
    assert_eq!(state.presence, PresenceSettings::default());
    assert!(!state.presence.enabled);
    assert!(!state.hide_app_icon);

    state.presence = PresenceSettings {
        enabled: true,
        absence_timeout_seconds: NonZeroU32::new(95).unwrap(),
        camera: Some("/dev/v4l/by-id/usb-camera-video-index0".into()),
    };
    state.hide_app_icon = true;
    state.save_status_playback(&path).unwrap();
    let saved = StatusPlayback::load_status_playback(Some(&path)).unwrap();
    assert_eq!(saved.presence, state.presence);
    assert!(saved.hide_app_icon);

    state.presence.absence_timeout_seconds = NonZeroU32::new(5).unwrap();
    assert!(state.save_status_playback(&path).is_err());
    assert_eq!(
        StatusPlayback::load_status_playback(Some(&path))
            .unwrap()
            .presence,
        saved.presence
    );
}

#[test]
fn round_trip_replaces_saved_selection_and_preserves_long_minute_interval() {
    let (_directory, path) = temporary_playlist_state();
    let mut state = StatusPlayback::load_status_playback(Some(&path)).expect("default state");
    state.save_status_playback(&path).expect("initial save");
    state.settings.slideshows.push(StatusPlaylist {
        name: "Night".into(),
        styles: vec![Preset(CyreneBow), Preset(YolandaKokomi)],
        interval_minutes: NonZeroU32::new(10_081).expect("nonzero"),
    });
    state.playback = StatusPlaybackMode::Slideshow(PlaylistChoice::Custom("Night".into()));
    state.save_status_playback(&path).expect("replace state");
    let saved = StatusPlayback::load_status_playback(Some(&path)).expect("read saved state");
    assert_eq!(saved, state);
    assert_eq!(
        saved
            .playing_saved_playlist()
            .expect("active playlist")
            .slide_duration(),
        Duration::from_secs(604_860)
    );
}

#[test]
fn imported_layout_stays_with_its_id_after_edit_and_restart() {
    use crate::wallpaper::status_import::{PanelAppearance, PanelPlacement};
    use crate::wallpaper::status_style::StyleArrangement;

    let (directory, state) = temporary_playlist_state();
    let mut carousel =
        StatusCarousel::new_status_carousel(StatusPlayback::default(), Some(state.clone()), None);
    let id = NonZeroU32::MIN;
    let imported = WallpaperId::Imported(id);
    let path = directory.path().join("photo.jpg");
    let mut wallpaper = ImportedWallpaper {
        id,
        name: "Test photo".into(),
        path: path.clone(),
        placement: PanelPlacement::Left,
        appearance: PanelAppearance::Glass,
    };
    carousel
        .apply_imported_wallpaper(wallpaper.clone())
        .unwrap();
    let mut playback = carousel.state.clone();
    playback.settings.favorites.styles.push(imported);
    carousel.update_status_playback(playback).unwrap();

    wallpaper.placement = PanelPlacement::Right;
    wallpaper.appearance = PanelAppearance::Opaque;
    carousel.apply_imported_wallpaper(wallpaper).unwrap();
    let persisted = StatusPlayback::load_status_playback(Some(&state)).unwrap();
    let restarted = StatusCarousel::new_status_carousel(persisted, Some(state), None);

    assert_eq!(restarted.state.imports.len(), 1);
    assert_eq!(restarted.state.settings.favorites.styles, [imported]);
    assert_eq!(restarted.current, imported);
    assert_eq!(restarted.wallpaper_path(imported), Some(path.as_path()));
    let style = restarted.wallpaper_style(imported);
    assert!(
        matches!(style.arrangement, StyleArrangement::Sides { left, right } if left.groups.is_empty() && left.clock.is_some() && right.groups.len() == 2 && right.clock.is_none())
    );
    assert!(style.palette.panel.1 >= 0.99);
}

#[test]
fn failed_import_yields_solid_background_and_preserves_saved_selection() {
    use crate::wallpaper::status_import::{PanelAppearance, PanelPlacement};

    let (directory, state) = temporary_playlist_state();
    let id = NonZeroU32::MIN;
    let imported = WallpaperId::Imported(id);
    let mut carousel =
        StatusCarousel::new_status_carousel(StatusPlayback::default(), Some(state), None);
    carousel
        .apply_imported_wallpaper(ImportedWallpaper {
            id,
            name: "Missing photo".into(),
            path: directory.path().join("missing.jpg"),
            placement: PanelPlacement::Split,
            appearance: PanelAppearance::Glass,
        })
        .unwrap();

    carousel.skip_failed_wallpaper(imported);

    assert_eq!(carousel.current, WallpaperId::PLAIN);
    assert!(carousel.playback_art_unavailable());
    assert_eq!(carousel.state.playback, StatusPlaybackMode::Fixed(imported));
}
