//! Copy a display profile and its artwork into a portable directory.

use std::{
    ffi::OsStr,
    fs,
    io::Write as _,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, ensure};
use image::{ImageFormat, ImageReader};

use crate::{
    config::{StatusConfig, StatusConfigFile, status_config_text},
    metrics::build_status_feeds,
    wallpaper::read_style_wallpapers,
};

/// Filename of the configuration in a portable profile.
pub const PROFILE_CONFIG_NAME: &str = "config.toml";

/// Copy the active profile into a new directory.
pub fn export_profile(source: Option<&Path>, destination: &Path) -> anyhow::Result<()> {
    copy_profile(source, &destination.join(PROFILE_CONFIG_NAME), None)
}

/// Import a portable directory as a new profile, leaving existing profiles intact.
pub fn import_profile(source: &Path, destination: &Path) -> anyhow::Result<()> {
    let source = source
        .canonicalize()
        .context("cannot find portable profile")?;
    ensure!(source.is_dir(), "select a portable profile directory");
    let config = source.join(PROFILE_CONFIG_NAME);
    portable_asset(&config, Some(&source))
        .with_context(|| format!("cannot read portable profile file {}", config.display()))?;
    ensure!(
        config.is_file(),
        "portable profile is missing {}",
        config.display()
    );
    copy_profile(Some(&config), destination, Some(&source))
}

fn copy_profile(
    source: Option<&Path>,
    config_path: &Path,
    portable_root: Option<&Path>,
) -> anyhow::Result<()> {
    let config_path =
        std::path::absolute(config_path).context("cannot resolve profile destination")?;
    let destination = config_path.parent().context("profile needs a directory")?;
    ensure!(
        !destination.exists(),
        "choose a new profile directory: {}",
        destination.display()
    );

    let source = source
        .map(std::path::absolute)
        .transpose()
        .context("cannot resolve source profile")?;
    let mut config = StatusConfigFile::new(source).load_status_config()?;
    if portable_root.is_some() {
        // Imported settings must not choose an executable or a credential on this machine.
        config.tailscale.command = StatusConfig::default().tailscale.command;
        if let Some(proxy) = &mut config.ai_usage.proxy {
            proxy.token_env = None;
        }
    }
    build_status_feeds(&config).context("portable profile has invalid data sources")?;
    // T3 sessions and the environments they authorize are local to the display.
    config.ai_usage.t3 = None;
    let parent = destination
        .parent()
        .context("profile cannot replace the filesystem root")?;
    fs::create_dir_all(parent).context("cannot create profile parent folder")?;
    let staging = tempfile::Builder::new()
        .prefix(".server-status-profile-")
        .tempdir_in(parent)
        .context("cannot stage portable profile")?;
    let staging_path = staging.path();

    // Camera access needs consent on each device, and camera IDs belong to
    // this device. A copied profile starts with sleep off and no chosen camera.
    config.camera_sleep.enabled = false;
    config.camera_sleep.camera = None;
    config.camera_sleep.stay_signed_in = false;
    copy_images(&mut config, staging_path, portable_root)?;
    copy_presets(&mut config, staging_path, portable_root)?;

    let filename = config_path
        .file_name()
        .context("profile needs a configuration filename")?;
    let staged_config = staging_path.join(filename);
    let mut config_file =
        fs::File::create(&staged_config).context("cannot write profile configuration")?;
    config_file.write_all(status_config_text(&config)?.as_bytes())?;
    config_file.sync_all()?;
    drop(config_file);

    publish_profile(staging_path, destination, filename)
}

fn copy_images(
    config: &mut StatusConfig,
    staging: &Path,
    portable_root: Option<&Path>,
) -> anyhow::Result<()> {
    let images = &mut config.wallpapers.images;
    if images.is_empty() {
        return Ok(());
    }
    fs::create_dir(staging.join("images")).context("cannot create profile images directory")?;
    for (index, image) in images.iter_mut().enumerate() {
        let name = image.wallpaper_name().to_owned();
        let context = || format!("cannot copy wallpaper {name}");
        let source = portable_asset(&image.path, portable_root).with_context(context)?;
        ensure!(source.is_file(), "wallpaper is not a regular file: {name}");
        let format = ImageReader::open(&source)
            .and_then(ImageReader::with_guessed_format)
            .with_context(context)?
            .format();
        let extension = match format {
            Some(ImageFormat::Png) => "png",
            Some(ImageFormat::Jpeg) => "jpg",
            _ => anyhow::bail!("wallpaper is not PNG or JPEG: {name}"),
        };
        // The ID is free text, so it cannot name a file.
        // A slash also works on Windows, and the profile can move to another system.
        let copy = format!("images/wallpaper-{}.{extension}", index + 1);
        fs::copy(source, staging.join(&copy)).with_context(context)?;
        image.path = copy.into();
    }
    Ok(())
}

fn copy_presets(
    config: &mut StatusConfig,
    staging: &Path,
    portable_root: Option<&Path>,
) -> anyhow::Result<()> {
    let Some(folder) = &config.wallpapers.presets else {
        return Ok(());
    };
    let source = portable_asset(folder, portable_root)?;
    let preset_folder = PathBuf::from("presets");
    let destination = staging.join(&preset_folder);
    fs::create_dir(&destination).context("cannot create profile presets directory")?;
    for image in read_style_wallpapers(&source)
        .with_context(|| format!("cannot read preset folder {}", source.display()))?
        .into_values()
    {
        let name = image
            .file_name()
            .context("preset is missing its filename")?;
        let asset = portable_asset(&image, portable_root)?;
        fs::copy(asset, destination.join(name)).context("cannot copy preset wallpaper")?;
    }
    config.wallpapers.presets = Some(preset_folder);
    Ok(())
}

fn portable_asset(path: &Path, portable_root: Option<&Path>) -> anyhow::Result<PathBuf> {
    let Some(root) = portable_root else {
        return Ok(path.to_path_buf());
    };
    let path = path
        .canonicalize()
        .context("cannot read asset in portable profile")?;
    ensure!(
        path.starts_with(root),
        "portable profile references a file outside its folder"
    );
    Ok(path)
}

fn publish_profile(staging: &Path, destination: &Path, filename: &OsStr) -> anyhow::Result<()> {
    fs::create_dir(destination)
        .with_context(|| format!("cannot create new profile at {}", destination.display()))?;
    let publish = || -> std::io::Result<()> {
        for entry in fs::read_dir(staging)? {
            let entry = entry?;
            let name = entry.file_name();
            if name != filename {
                fs::rename(entry.path(), destination.join(name))?;
            }
        }
        fs::rename(staging.join(filename), destination.join(filename))
    };
    if let Err(error) = publish() {
        if let Err(cleanup) = fs::remove_dir_all(destination) {
            log::warn!("could not remove an incomplete profile: {cleanup}");
        }
        return Err(error).context("cannot save portable profile");
    }
    Ok(())
}

#[cfg(test)]
mod tests;
