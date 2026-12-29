use super::*;
use crate::wallpaper::{ImportedWallpaper, StatusPlaybackMode, WallpaperId};
use std::num::NonZeroU32;

fn write_profile_config(directory: &Path, text: &str) -> PathBuf {
    fs::create_dir(directory).unwrap();
    let config = directory.join(PROFILE_CONFIG_NAME);
    fs::write(&config, text).unwrap();
    config
}

fn playback_with_wallpaper(name: &str, path: PathBuf) -> StatusPlayback {
    let mut state = StatusPlayback::default();
    state.imports.push(ImportedWallpaper {
        id: NonZeroU32::MIN,
        name: name.into(),
        path,
        placement: Default::default(),
        appearance: Default::default(),
    });
    state
}

#[test]
fn invalid_profile_paths_are_reported_before_publication() {
    let temp = tempfile::tempdir().unwrap();
    let dest = temp.path().join("output");
    let error = import_profile(temp.path(), &dest).unwrap_err();
    assert!(error.to_string().contains(PROFILE_CONFIG_NAME));
    let config = write_profile_config(&temp.path().join("source"), "preset_wallpapers = 'missing'");
    let error = export_profile(Some(&config), &dest).unwrap_err();
    assert!(error.to_string().contains("missing"));
    assert!(!dest.exists());
}

#[test]
fn portable_profile_keeps_wallpapers_and_favorites_after_export_and_import() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let config = write_profile_config(
        &root.join("source"),
        "[[host]]\nname = 'Example host'\nsource = 'glances'\nurl = 'http://127.0.0.1:61208'\n",
    );
    let art = root.join("photo.png");
    image::RgbaImage::new(2, 2).save(&art).unwrap();
    let mut original = playback_with_wallpaper("Photo", art.clone());
    let selection = WallpaperId::Imported(original.imports[0].id);
    original.settings.favorites.styles.push(selection);
    original.playback = StatusPlaybackMode::Fixed(selection);
    original.keep_awake = true;
    original.presence.enabled = true;
    original.presence.stay_signed_in = true;
    original.presence.absence_timeout_seconds = NonZeroU32::new(90).unwrap();
    original.presence.camera = Some("/dev/v4l/by-id/usb-camera-video-index0".into());
    original
        .save_status_playback(&status_state_path(Some(&config)).unwrap())
        .unwrap();

    let portable = root.join("portable");
    export_profile(Some(&config), &portable).unwrap();
    let restored = root.join("restored").join(PROFILE_CONFIG_NAME);
    let exported_state = status_state_path(Some(&portable.join(PROFILE_CONFIG_NAME))).unwrap();
    assert!(
        fs::read_to_string(exported_state)
            .unwrap()
            .contains("images/wallpaper-1.png")
    );
    import_profile(&portable, &restored).unwrap();
    fs::remove_file(art).unwrap();
    fs::remove_dir_all(portable).unwrap();

    let restored_config = load_status_config(Some(&restored)).unwrap();
    assert_eq!(restored_config, load_status_config(Some(&config)).unwrap());
    let state_path = status_state_path(Some(&restored)).unwrap();
    let mut state = StatusPlayback::load_status_playback(Some(&state_path)).unwrap();
    let restored_art = state.imports[0].path.clone();
    assert!(restored_art.starts_with(root.join("restored")));
    assert!(image::open(restored_art).is_ok());
    state.imports[0].path = original.imports[0].path.clone();
    // Camera access needs consent on the new device. The timeout is kept.
    assert!(!state.presence.enabled);
    assert_eq!(state.presence.camera, None);
    assert!(!state.presence.stay_signed_in);
    assert_eq!(state.presence.absence_timeout_seconds.get(), 90);
    state.presence.enabled = true;
    state.presence.stay_signed_in = true;
    state.presence.camera = original.presence.camera.clone();
    assert_eq!(state, original);
}

#[test]
fn import_rejects_art_outside_the_selected_profile() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let portable = root.join("portable");
    let config = write_profile_config(&portable, "");
    let art = root.join("outside.png");
    image::RgbaImage::new(1, 1).save(&art).unwrap();
    playback_with_wallpaper("Outside", art)
        .save_status_playback(&status_state_path(Some(&config)).unwrap())
        .unwrap();

    let destination = root.join("restored");
    let error = import_profile(&portable, &destination.join(PROFILE_CONFIG_NAME)).unwrap_err();
    assert!(
        error
            .chain()
            .any(|cause| cause.to_string()
                == "portable profile references a file outside its folder")
    );
    assert!(!destination.exists());
}

#[test]
fn import_rejects_a_profile_with_invalid_feed_configuration() {
    let temporary = tempfile::tempdir().unwrap();
    let portable = temporary.path().join("portable");
    let config = write_profile_config(
        &portable,
        "[[host]]\nname = 'Example host'\nsource = 'glances'\nurl = 'ftp://example.com'\n",
    );
    StatusPlayback::default()
        .save_status_playback(&status_state_path(Some(&config)).unwrap())
        .unwrap();

    let destination = temporary.path().join("restored");
    let error = import_profile(&portable, &destination.join(PROFILE_CONFIG_NAME)).unwrap_err();
    assert!(
        error
            .chain()
            .any(|cause| cause.to_string() == "invalid Glances URL for Example host")
    );
    assert!(!destination.exists());
}

#[test]
fn export_does_not_replace_an_existing_profile() {
    let temporary = tempfile::tempdir().unwrap();
    let existing = temporary.path().join(PROFILE_CONFIG_NAME);
    fs::write(&existing, "# keep me\n").unwrap();

    let result = export_profile(Some(&existing), temporary.path());

    assert!(result.is_err());
    assert_eq!(fs::read_to_string(existing).unwrap(), "# keep me\n");
}

#[test]
fn imported_profiles_cannot_select_local_commands_or_credentials() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let config = write_profile_config(
        &root.join("source"),
        "[tailscale]\ncommand='custom'\n[usage_proxy]\nurl='https://usage.example.org/summary'\ntoken_env='FIXTURE_USAGE_TOKEN'",
    );
    let dest = root.join("restored").join(PROFILE_CONFIG_NAME);
    let exported = root.join("exported");
    export_profile(Some(&config), &exported).unwrap();
    import_profile(&exported, &dest).unwrap();
    let restored = load_status_config(Some(&dest)).unwrap();
    assert_eq!(
        restored.tailscale.command,
        StatusConfig::default().tailscale.command
    );
    let proxy = toml::to_string(&restored.usage_proxy.unwrap()).unwrap();
    assert!(proxy.contains("https://usage.example.org/summary"));
    assert!(!proxy.contains("token_env"));

    fs::write(&config, "[usage_proxy]\nurl='invalid'").unwrap();
    let portable = root.join("portable");
    assert!(export_profile(Some(&config), &portable).is_err());
    assert!(!portable.exists());
}
