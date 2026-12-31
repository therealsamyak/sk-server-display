use super::*;

fn write_profile_config(directory: &Path, text: &str) -> PathBuf {
    fs::create_dir(directory).unwrap();
    let config = directory.join(PROFILE_CONFIG_NAME);
    fs::write(&config, text).unwrap();
    config
}

fn load_profile(config: &Path) -> StatusConfig {
    StatusConfigFile::new(Some(config.into()))
        .load_status_config()
        .unwrap()
}

#[test]
fn invalid_profile_paths_are_reported_before_publication() {
    let temp = tempfile::tempdir().unwrap();
    let dest = temp.path().join("output");
    let error = import_profile(temp.path(), &dest).unwrap_err();
    assert!(error.to_string().contains(PROFILE_CONFIG_NAME));
    let config = write_profile_config(
        &temp.path().join("source"),
        "wallpapers.presets = 'missing'",
    );
    let error = export_profile(Some(&config), &dest).unwrap_err();
    assert!(error.to_string().contains("missing"));
    assert!(!dest.exists());
}

#[test]
fn portable_profile_keeps_wallpapers_and_favorites_after_export_and_import() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let art = root.join("photo.png");
    image::RgbaImage::new(2, 2).save(&art).unwrap();
    // The ID is free text, and the app must not use it as a file name.
    let config = write_profile_config(
        &root.join("source"),
        r#"# Private note
[power]
keep_awake = true

[[host]]
name = "Example host"
source = "glances"
url = "http://127.0.0.1:61208"

[camera_sleep]
enabled = true
stay_signed_in = true
absence_timeout_seconds = 90
camera = "/dev/v4l/by-id/usb-camera-video-index0"
active_hours = { start = "09:00", end = "17:00" }

[ai_usage.t3]
time_zone = "UTC"
servers = ["https://t3.example.com"]

[wallpapers]
show = "../photo"
favorites = ["../photo"]

[[wallpapers.images]]
id = "../photo"
name = "Photo"
path = "../photo.png"
"#,
    );

    let portable = root.join("portable");
    export_profile(Some(&config), &portable).unwrap();
    let exported = fs::read_to_string(portable.join(PROFILE_CONFIG_NAME)).unwrap();
    assert!(
        exported.contains("path = \"images/wallpaper-1.png\""),
        "{exported}"
    );
    for private in ["Private note", "t3.example.com", "usb-camera"] {
        assert!(!exported.contains(private), "{exported}");
    }
    let exported_config = load_profile(&portable.join(PROFILE_CONFIG_NAME));
    assert!(exported_config.camera_sleep.enabled);
    assert!(exported_config.camera_sleep.stay_signed_in);
    assert_eq!(exported_config.camera_sleep.camera, None);
    let restored = root.join("restored").join(PROFILE_CONFIG_NAME);
    import_profile(&portable, &restored).unwrap();
    fs::remove_file(art).unwrap();
    fs::remove_dir_all(portable).unwrap();

    let mut original = load_profile(&config);
    let restored = load_profile(&restored);
    let restored_art = &restored.wallpapers.images[0].path;
    assert!(restored_art.starts_with(root.join("restored")));
    assert!(image::open(restored_art).is_ok());
    assert!(restored.camera_sleep.enabled);
    assert!(restored.camera_sleep.stay_signed_in);
    assert_eq!(restored.camera_sleep.camera, None);
    // Camera IDs belong to one device. Other camera sleep settings stay.
    original.camera_sleep.camera = None;
    original.ai_usage.source = UsageSource::Local;
    original.wallpapers.images[0].path = restored_art.clone();
    assert_eq!(restored, original);
}

#[test]
fn import_rejects_art_outside_the_selected_profile() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let portable = root.join("portable");
    write_profile_config(
        &portable,
        "[[wallpapers.images]]\nid = 'outside'\npath = '../outside.png'",
    );
    image::RgbaImage::new(1, 1)
        .save(root.join("outside.png"))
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
    write_profile_config(
        &portable,
        "[[host]]\nname = 'Example host'\nsource = 'glances'\nurl = 'ftp://example.com'\n",
    );

    let destination = temporary.path().join("restored");
    let error = import_profile(&portable, &destination.join(PROFILE_CONFIG_NAME)).unwrap_err();
    assert!(error.to_string().contains("config.toml:4:7: host[0].url: "));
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
        "[tailscale]\ncommand='custom'\n[ai_usage.proxy]\nurl='https://usage.example.org/summary'\ntoken_env='FIXTURE_USAGE_TOKEN'",
    );
    let dest = root.join("restored").join(PROFILE_CONFIG_NAME);
    let exported = root.join("exported");
    export_profile(Some(&config), &exported).unwrap();
    import_profile(&exported, &dest).unwrap();
    let restored = load_profile(&dest);
    assert_eq!(
        restored.tailscale.command,
        StatusConfig::default().tailscale.command
    );
    let UsageSource::Proxy(proxy) = restored.ai_usage.source else {
        panic!("the proxy is missing");
    };
    assert_eq!(proxy.url, "https://usage.example.org/summary");
    assert_eq!(proxy.token_env, None);

    fs::write(&config, "[ai_usage.proxy]\nurl='invalid'").unwrap();
    let portable = root.join("portable");
    assert!(export_profile(Some(&config), &portable).is_err());
    assert!(!portable.exists());
}
