use std::{
    collections::{HashMap, HashSet},
    num::NonZeroU32,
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
    let first = carousel.current;
    let mut cycle = Vec::new();
    for _ in &expected {
        cycle.push(carousel.current);
        carousel.step_slideshow(true);
    }
    assert_eq!(carousel.current, first);
    for expected in cycle.into_iter().rev() {
        carousel.step_slideshow(false);
        assert_eq!(carousel.current, expected);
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
fn rotation_skips_missing_art_and_wraps_in_order() {
    let list = StatusPlaylist {
        name: "Test".into(),
        styles: vec![Preset(CyreneBow), Preset(FurinaDeep), Preset(YolandaKokomi)],
        interval_minutes: NonZeroU32::MIN,
    };
    let available = |style| style != Preset(FurinaDeep);
    for forward in [true, false] {
        for (current, expected) in [(CyreneBow, YolandaKokomi), (YolandaKokomi, CyreneBow)] {
            assert_eq!(
                list.adjacent_playlist_slide(Some(Preset(current)), forward, available),
                Some(Preset(expected))
            );
        }
    }
    assert_eq!(list.adjacent_playlist_slide(None, true, |_| false), None);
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
