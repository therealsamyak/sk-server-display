use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use rand::{SeedableRng as _, rngs::StdRng};

use super::super::{
    DEFAULT_SLIDESHOW_INTERVAL, PlaylistChoice, StatusCarousel, StatusPlayback, StatusPlaybackMode,
    StatusPlaylist,
    StatusStyleName::{CyreneBow, FurinaDeep, Plain, YolandaKokomi},
    WallpaperId::{self, Preset},
    temporary_playlist_state,
};

#[test]
fn all_slideshow_shuffles_and_loops_the_preset_gallery() {
    let (directory, path) = temporary_playlist_state();
    let gallery = [CyreneBow, FurinaDeep, YolandaKokomi, Plain];
    let presets = gallery
        .into_iter()
        .map(|style| (style, directory.path().join(style.style_name_text())))
        .collect();
    let state = StatusPlayback::default();
    let mut carousel =
        StatusCarousel::new_status_carousel(state.clone(), Some(path.clone()), Some(presets));
    carousel
        .play_status_playlist(PlaylistChoice::All, state.settings.clone())
        .unwrap();
    let saved = StatusPlayback::load_status_playback(Some(&path)).unwrap();
    assert_eq!(
        saved.playback,
        StatusPlaybackMode::Slideshow(PlaylistChoice::All)
    );
    assert_eq!(saved.settings, state.settings);

    carousel.refresh_all_playlist(&mut StdRng::seed_from_u64(42));
    carousel.select_first_available_slide();
    let playlist = carousel.playing_playlist().unwrap();
    let ordered = &playlist.styles;
    let expected = [Preset(YolandaKokomi), Preset(FurinaDeep), Preset(CyreneBow)];
    assert_eq!(
        ordered.iter().copied().collect::<HashSet<_>>(),
        HashSet::from(expected)
    );
    assert_ne!(ordered, &expected);
    assert_eq!(ordered.len(), expected.len());
    assert_eq!(
        playlist.slide_duration(),
        state.settings.favorites.slide_duration()
    );
    let order = playlist.styles.clone();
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
    let (directory, path) = temporary_playlist_state();
    let state = StatusPlayback {
        playback: StatusPlaybackMode::Slideshow(PlaylistChoice::All),
        ..StatusPlayback::default()
    };
    state.save_status_playback(&path).unwrap();
    let mut restarted = StatusCarousel::new_status_carousel(
        StatusPlayback::load_status_playback(Some(&path)).unwrap(),
        Some(path),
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
    let state = StatusPlayback {
        playback: StatusPlaybackMode::Slideshow(PlaylistChoice::All),
        ..StatusPlayback::default()
    };
    let mut carousel = StatusCarousel::new_status_carousel(state, None, Some(presets.clone()));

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
        styles: vec![preset],
        interval_minutes: DEFAULT_SLIDESHOW_INTERVAL,
    };
    for playback in [
        StatusPlaybackMode::Fixed(preset),
        StatusPlaybackMode::Slideshow(PlaylistChoice::Favorites),
        StatusPlaybackMode::Slideshow(PlaylistChoice::Custom(list.name.clone())),
    ] {
        let mut state = StatusPlayback {
            playback,
            ..StatusPlayback::default()
        };
        state.settings.favorites.styles.push(preset);
        state.settings.slideshows.push(list.clone());
        let mut carousel = StatusCarousel::new_status_carousel(state, None, Some(presets.clone()));
        carousel.skip_failed_wallpaper(preset);
        assert_eq!(carousel.current, WallpaperId::PLAIN);

        assert!(carousel.replace_wallpaper_presets(Some(presets.clone())));
        assert_eq!(carousel.current, preset);
    }
}

#[test]
fn preset_refresh_preserves_an_explicit_solid_slide() {
    let mut state = StatusPlayback {
        playback: StatusPlaybackMode::Slideshow(PlaylistChoice::Favorites),
        ..StatusPlayback::default()
    };
    state.settings.favorites.styles = vec![Preset(CyreneBow), WallpaperId::PLAIN];
    let mut carousel = StatusCarousel::new_status_carousel(state, None, None);
    carousel.replace_wallpaper_presets(Some(HashMap::from([(CyreneBow, "art.png".into())])));
    assert_eq!(carousel.current, WallpaperId::PLAIN);
}

#[test]
fn editing_the_running_slideshow_replaces_a_removed_slide() {
    let (_directory, path) = temporary_playlist_state();
    let presets = HashMap::from([
        (CyreneBow, PathBuf::from("cyrene.png")),
        (FurinaDeep, PathBuf::from("furina.png")),
    ]);
    let mut state = StatusPlayback {
        playback: StatusPlaybackMode::Slideshow(PlaylistChoice::Favorites),
        ..StatusPlayback::default()
    };
    state.settings.favorites.styles = vec![Preset(CyreneBow), Preset(FurinaDeep)];
    let mut carousel =
        StatusCarousel::new_status_carousel(state.clone(), Some(path), Some(presets));

    // A reorder keeps the current slide and its timer.
    let started = carousel.last_switch;
    state.settings.favorites.styles.reverse();
    carousel.update_slideshow_settings(state.clone()).unwrap();
    assert_eq!(carousel.current, Preset(CyreneBow));
    assert_eq!(carousel.last_switch, started);

    // A failed save changes nothing.
    let saved_path = carousel.state_path.take();
    let mut emptied = state.clone();
    emptied.settings.favorites.styles.clear();
    assert!(carousel.update_slideshow_settings(emptied.clone()).is_err());
    assert_eq!(carousel.current, Preset(CyreneBow));
    assert_eq!(carousel.state, state);
    carousel.state_path = saved_path;

    state.settings.favorites.styles = vec![Preset(FurinaDeep)];
    carousel.update_slideshow_settings(state).unwrap();
    assert_eq!(carousel.current, Preset(FurinaDeep));
    carousel.update_slideshow_settings(emptied).unwrap();
    assert_eq!(carousel.current, WallpaperId::PLAIN);
}
