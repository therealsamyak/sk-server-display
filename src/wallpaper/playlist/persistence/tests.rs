use std::{num::NonZeroU32, time::Duration};

use crate::platform::{ActiveHours, TimeOfDay};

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
    // A state file as version 0.2.2 wrote it.
    let older = r#"imports = []

[settings]
slideshows = []

[settings.favorites]
name = "Favorites"
styles = ["cyrene-bow"]
interval_minutes = 60

[playback]
mode = "fixed"
selection = "plain"
"#;
    std::fs::write(&path, older).unwrap();
    let mut state = StatusPlayback::load_status_playback(Some(&path)).unwrap();
    assert_eq!(state.settings.favorites.styles, [Preset(CyreneBow)]);
    assert_eq!(
        state.playback,
        StatusPlaybackMode::Fixed(WallpaperId::PLAIN)
    );
    assert_eq!(state.presence, PresenceSettings::default());
    assert!(!state.presence.enabled);
    assert!(!state.hide_app_icon);
    assert!(!state.release_candidates);
    assert!(!state.keep_awake);
    use crate::metrics::agent_usage::UsageRange;
    assert_eq!(state.usage_range, UsageRange::Week);
    state.usage_range = UsageRange::Quarter;

    state.presence = PresenceSettings {
        enabled: true,
        absence_timeout_seconds: NonZeroU32::new(95).unwrap(),
        camera: Some("/dev/v4l/by-id/usb-camera-video-index0".into()),
        stay_signed_in: true,
        active_hours: ActiveHours {
            enabled: true,
            start: TimeOfDay::from_hour_minute(22, 0).unwrap(),
            end: TimeOfDay::from_hour_minute(6, 30).unwrap(),
        },
    };
    state.hide_app_icon = true;
    state.release_candidates = true;
    state.keep_awake = true;
    state.save_status_playback(&path).unwrap();
    let saved = StatusPlayback::load_status_playback(Some(&path)).unwrap();
    assert_eq!(saved.presence, state.presence);
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("start = \"22:00\"")
    );
    assert!(saved.hide_app_icon);
    assert!(saved.release_candidates);
    assert!(saved.keep_awake);
    assert_eq!(saved.usage_range, UsageRange::Quarter);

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
    use crate::wallpaper::import::{PanelAppearance, PanelPlacement};
    use crate::wallpaper::style::StyleArrangement;

    let (directory, state) = temporary_playlist_state();
    let mut carousel = StatusCarousel::new(StatusPlayback::default(), Some(state.clone()), None);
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
    let restarted = StatusCarousel::new(persisted, Some(state), None);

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
    use crate::wallpaper::import::{PanelAppearance, PanelPlacement};

    let (directory, state) = temporary_playlist_state();
    let id = NonZeroU32::MIN;
    let imported = WallpaperId::Imported(id);
    let mut carousel = StatusCarousel::new(StatusPlayback::default(), Some(state), None);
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

    // The user previews it again. Automatic rotation still skips it until the
    // preview is saved.
    assert!(carousel.wallpaper_preview_path(imported).is_some());
    assert_eq!(carousel.wallpaper_path(imported), None);
    let saved_path = carousel.state_path.take();
    assert!(carousel.apply_saved_wallpaper(imported).is_err());
    assert_eq!(carousel.wallpaper_path(imported), None);
    carousel.state_path = saved_path;
    carousel.apply_saved_wallpaper(imported).unwrap();
    assert_eq!(carousel.current, imported);
    assert!(carousel.wallpaper_path(imported).is_some());
}

#[test]
fn hand_written_state_file_needs_only_the_changed_keys() {
    let (_directory, path) = temporary_playlist_state();
    std::fs::write(&path, "").unwrap();
    let state = StatusPlayback::load_status_playback(Some(&path)).unwrap();
    assert_eq!(state, StatusPlayback::default());

    std::fs::write(&path, "keep_awake = true\n").unwrap();
    let state = StatusPlayback::load_status_playback(Some(&path)).unwrap();
    assert_eq!(
        state,
        StatusPlayback {
            keep_awake: true,
            ..StatusPlayback::default()
        }
    );
}

#[test]
fn documented_state_file_loads() {
    let guide = include_str!("../../../../docs/configuration.md");
    let (_, section) = guide.split_once("## State file").unwrap();
    let (_, example) = section.split_once("```toml").unwrap();
    let (example, _) = example.split_once("```").unwrap();
    let (directory, path) = temporary_playlist_state();
    std::fs::write(&path, example).unwrap();
    let state = StatusPlayback::load_status_playback(Some(&path)).unwrap();
    assert_eq!(
        state.imports[0].path,
        directory.path().join("images/lake.jpg")
    );
    let playlist = state.playing_saved_playlist().unwrap();
    assert_eq!(playlist.name, "Night");
    assert_eq!(playlist.styles.len(), 2);
    assert_eq!(playlist.styles[1], Preset(YolandaKokomi));
}
