//! Updates of macOS and its Command Line Tools from the last check of macOS.
//!
//! macOS has no public mark for a waiting restart, and no way for an app to
//! install a system update, so this only reads the list and opens the settings.

use std::{path::Path, process::Command};

use anyhow::{Context as _, Result, bail};
use gpui::App;

use super::{SystemRestartError, SystemUpdateNotice};

const SOFTWARE_UPDATE_PREFERENCES: &str = "/Library/Preferences/com.apple.SoftwareUpdate.plist";
const SOFTWARE_UPDATE_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.Software-Update-Settings.extension";

/// macOS has no public mark for a waiting restart.
pub(super) async fn read_waiting_restart() -> Result<Option<SystemUpdateNotice>> {
    Ok(None)
}

pub(super) async fn find_available_update() -> Result<Option<SystemUpdateNotice>> {
    if !Path::new(SOFTWARE_UPDATE_PREFERENCES).exists() {
        return Ok(None);
    }
    let output = Command::new("/usr/bin/plutil")
        .args(["-extract", "RecommendedUpdates", "json", "-o", "-"])
        .arg(SOFTWARE_UPDATE_PREFERENCES)
        .output()
        .context("could not start plutil")?;
    if output.status.success() {
        return recommended_updates_notice(&output.stdout);
    }
    // plutil reports an absent key as a failure. macOS then has no list yet.
    let message = [output.stdout, output.stderr].concat();
    if String::from_utf8_lossy(&message).contains("No value at that key path") {
        return Ok(None);
    }
    bail!("could not read the macOS update list")
}

/// Selects macOS and the Command Line Tools from the `RecommendedUpdates` list
/// as JSON. The list also has Safari, printer drivers and other apps.
fn recommended_updates_notice(json: &[u8]) -> Result<Option<SystemUpdateNotice>> {
    #[derive(serde::Deserialize)]
    struct RecommendedUpdate {
        #[serde(rename = "Display Name")]
        display_name: String,
        #[serde(rename = "Identifier", default)]
        identifier: String,
        #[serde(rename = "Product Key", default)]
        product_key: String,
    }

    impl RecommendedUpdate {
        /// Uses the keys, because macOS can translate the name.
        fn is_system_update(&self) -> bool {
            self.product_key.starts_with("MSU_UPDATE_")
                || self.identifier.starts_with("MSU_UPDATE_")
                || self.identifier.starts_with("Command Line Tools")
        }
    }

    let updates: Vec<RecommendedUpdate> =
        serde_json::from_slice(json).context("could not read the macOS update list")?;
    let titles: Vec<_> = updates
        .into_iter()
        .filter(RecommendedUpdate::is_system_update)
        .map(|update| update.display_name)
        .collect();
    Ok(
        (!titles.is_empty()).then_some(SystemUpdateNotice::Available {
            titles,
            has_update_screen: true,
        }),
    )
}

/// Never needed, because macOS reports no waiting restart.
pub(super) async fn request_system_restart(_installs: bool) -> Result<(), SystemRestartError> {
    Err(SystemRestartError::NotPermitted)
}

pub(super) fn open_update_screen(cx: &App) {
    cx.open_url(SOFTWARE_UPDATE_SETTINGS_URL);
}

#[cfg(test)]
mod tests {
    use super::*;

    const OTHER_UPDATES: &str = r#"
        {"Display Name": "Safari", "Display Version": "16.0", "Identifier": "Safari16.0Auto",
         "Product Key": "012-00001"},
        {"Display Name": "Printer Software", "Identifier": "PrinterSoftware",
         "Product Key": "012-00002"},
        {"Display Name": "macOS Helper App"}"#;

    fn titles(json: &str) -> Option<Vec<String>> {
        match recommended_updates_notice(json.as_bytes()).unwrap()? {
            SystemUpdateNotice::Available { titles, .. } => Some(titles),
            SystemUpdateNotice::RestartWaiting { .. } => panic!("macOS reports no restart"),
        }
    }

    #[test]
    fn macos_list_shows_only_system_updates() {
        assert_eq!(titles("[]"), None);
        assert_eq!(titles(&format!("[{OTHER_UPDATES}]")), None);
        let system = r#"
            {"Display Name": "macOS 12.6", "Identifier": "MSU_UPDATE_21G115_patch_12.6",
             "Product Key": "MSU_UPDATE_21G115_patch_12.6", "MobileSoftwareUpdate": true},
            {"Display Name": "Entwicklertools", "Identifier": "Command Line Tools for Xcode",
             "Product Key": "012-00003"}"#;
        assert_eq!(
            titles(&format!("[{OTHER_UPDATES},{system}]")),
            Some(vec!["macOS 12.6".into(), "Entwicklertools".into()])
        );
        assert!(recommended_updates_notice(b"{}").is_err());
    }
}
