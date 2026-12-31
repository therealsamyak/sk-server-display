//! Discover public GitHub releases and select the package for this device.

use std::{
    env::consts::{ARCH, EXE_SUFFIX, OS},
    time::Duration,
};

use anyhow::{Context as _, ensure};
use semver::Version;
use serde::{Deserialize, de::DeserializeOwned};
use ureq::{Agent, Body, http::Response};

const RELEASES: &str = "https://api.github.com/repos/therealsamyak/sk-server-display/releases";
const DOWNLOADS: &str = "https://github.com/therealsamyak/sk-server-display/releases/download";
const MAX_BUILD_SIZE: u64 = 1024 * 1024 * 1024;

/// Result of checking the latest public release for this device.
pub(crate) enum ReleaseCheck {
    Unavailable,
    Current,
    Available(ReleaseUpdate),
}

/// A newer build and the digest GitHub reports for its release asset.
#[derive(Clone)]
pub(crate) struct ReleaseUpdate {
    pub(crate) version: Version,
    pub(crate) size: u64,
    pub(crate) sha256: String,
    url: String,
}

impl ReleaseUpdate {
    /// Open the selected release binary for streaming verification.
    pub(crate) fn download_release_asset(&self) -> anyhow::Result<Response<Body>> {
        github_agent()
            .get(&self.url)
            .call()
            .context("Could not download the release build.")
    }
}

#[derive(Clone, Deserialize)]
struct GithubRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<GithubAsset>,
}

#[derive(Clone, Deserialize)]
struct GithubAsset {
    name: String,
    size: u64,
    digest: Option<String>,
}

/// Server of the UI tests, which only a debug build accepts.
fn fixture_server() -> Option<String> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let port = std::env::var("STATUS_DISPLAY_UPDATE_FIXTURE_PORT").ok()?;
    Some(format!("http://127.0.0.1:{}", port.parse::<u16>().ok()?))
}

fn github_agent() -> Agent {
    Agent::config_builder()
        .https_only(fixture_server().is_none())
        .proxy(None)
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_recv_response(Some(Duration::from_secs(10)))
        .timeout_recv_body(Some(Duration::from_secs(120)))
        .max_redirects(4)
        .user_agent(concat!("ServerStatusDisplay/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

/// Check GitHub for an anonymous public release that updates the installed build.
/// `release_candidates` also offers versions that GitHub marks as prereleases.
pub(crate) fn check_display_release(release_candidates: bool) -> anyhow::Result<ReleaseCheck> {
    let (api, downloads) = match fixture_server() {
        Some(root) => (format!("{root}/releases"), format!("{root}/download")),
        None => (RELEASES.to_owned(), DOWNLOADS.to_owned()),
    };
    let releases = if release_candidates {
        read_github_releases(&format!("{api}?per_page=20"))?.unwrap_or_default()
    } else {
        // The release that GitHub marks as latest, which is never a release candidate.
        let latest: Option<GithubRelease> = read_github_releases(&format!("{api}/latest"))?;
        Vec::from_iter(latest.filter(|release| !release.prerelease))
    };
    let installed = Version::parse(env!("CARGO_PKG_VERSION"))?;
    let asset = format!("server-status-display-{OS}-{ARCH}{EXE_SUFFIX}");
    select_release_update(releases, &downloads, &installed, &asset)
}

/// Read a GitHub releases URL. A private or empty repository gives no value.
fn read_github_releases<T: DeserializeOwned>(url: &str) -> anyhow::Result<Option<T>> {
    let response = github_agent()
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call();
    if matches!(response, Err(ureq::Error::StatusCode(404))) {
        return Ok(None);
    }
    response
        .context("Could not check GitHub for updates.")?
        .body_mut()
        .with_config()
        .limit(4 * 1024 * 1024)
        .read_json()
        .context("Could not read the latest release.")
}

/// Offers the highest version, because GitHub sorts by date.
fn select_release_update(
    releases: Vec<GithubRelease>,
    downloads: &str,
    installed: &Version,
    asset: &str,
) -> anyhow::Result<ReleaseCheck> {
    let newest = releases
        .into_iter()
        .filter(|release| !release.draft)
        .filter_map(|release| {
            let tag = &release.tag_name;
            let version = Version::parse(tag.strip_prefix('v').unwrap_or(tag)).ok()?;
            Some((version, release))
        })
        .max_by(|(a, _), (b, _)| release_order(a).cmp(&release_order(b)));
    let Some((version, release)) = newest else {
        return Ok(ReleaseCheck::Unavailable);
    };
    if release_order(&version) <= release_order(installed) {
        return Ok(ReleaseCheck::Current);
    }
    let binary = release
        .assets
        .into_iter()
        .find(|candidate| candidate.name == asset)
        .with_context(|| format!("Version {version} has no build for this device."))?;
    let digest = binary
        .digest
        .as_deref()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .filter(|digest| digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .context("GitHub did not supply a SHA-256 digest for the release build.")?;
    ensure!(
        (1..=MAX_BUILD_SIZE).contains(&binary.size),
        "The release build has an invalid size."
    );
    Ok(ReleaseCheck::Available(ReleaseUpdate {
        version,
        size: binary.size,
        sha256: digest.to_owned(),
        url: format!("{downloads}/{}/{asset}", release.tag_name),
    }))
}

/// Part of a prerelease label. As in SemVer, numbers sort before text.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum PrereleasePart<'a> {
    Number(u64),
    Text(&'a [u8]),
}

/// Sort key of a version. It also compares the numbers inside prerelease labels, so
/// `rc10` and `rc.10` come after `rc9`. A final version comes after its prereleases.
fn release_order(version: &Version) -> (u64, u64, u64, bool, Vec<PrereleasePart<'_>>) {
    let parts = version
        .pre
        .split('.')
        .flat_map(|label| {
            label
                .as_bytes()
                .chunk_by(|a, b| a.is_ascii_digit() == b.is_ascii_digit())
        })
        .map(|part| {
            let number = str::from_utf8(part).ok().and_then(|it| it.parse().ok());
            number.map_or(PrereleasePart::Text(part), PrereleasePart::Number)
        })
        .collect();
    let is_final = version.pre.is_empty();
    (version.major, version.minor, version.patch, is_final, parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const ASSET: &str = "server-status-display-windows-aarch64.exe";

    fn release(tag: &str, draft: bool, digest: &str) -> Value {
        json!({"tag_name": tag, "draft": draft, "prerelease": tag.contains('-'), "assets": [
            {"name": "server-status-display-windows-x86_64.exe", "size": 10, "digest": digest},
            {"name": ASSET, "size": 20, "digest": digest},
        ]})
    }

    fn select(releases: &Value, installed: &str) -> anyhow::Result<ReleaseCheck> {
        let releases = Vec::deserialize(releases)?;
        let installed = Version::parse(installed)?;
        select_release_update(releases, "https://example.com", &installed, ASSET)
    }

    #[test]
    fn offers_the_build_of_the_newest_release_for_this_device() {
        let digest = "f".repeat(64);
        let trusted = format!("sha256:{digest}");
        // GitHub sorts by date, so an old version line can come first.
        let releases = json!([
            release("v0.2.3", false, &trusted),
            release("v0.4.0-rc1", true, &trusted),
            release("nightly", false, &trusted),
            release("v0.3.0-rc9", false, &trusted),
            release("v0.3.0-rc10", false, &trusted),
        ]);
        let Ok(ReleaseCheck::Available(update)) = select(&releases, "0.3.0-rc9") else {
            panic!("expected an update");
        };
        assert_eq!(update.version.to_string(), "0.3.0-rc10");
        assert_eq!((update.size, update.sha256), (20, digest));
        assert_eq!(
            update.url,
            format!("https://example.com/v0.3.0-rc10/{ASSET}")
        );
        for installed in ["0.3.0-rc10", "0.3.0"] {
            assert!(matches!(
                select(&releases, installed),
                Ok(ReleaseCheck::Current)
            ));
        }
        assert!(matches!(
            select(&json!([]), "0.1.0"),
            Ok(ReleaseCheck::Unavailable)
        ));
        for digest in ["", "sha256:12", &"f".repeat(64)] {
            let error = select(&json!([release("v1.0.0", false, digest)]), "0.1.0").err();
            assert!(error.unwrap().to_string().contains("SHA-256"));
        }
    }

    #[test]
    fn numbers_in_prerelease_labels_sort_by_value() {
        let ordered = [
            "0.3.0-rc9",
            "0.3.0-rc9.1",
            "0.3.0-rc.10",
            "0.3.0",
            "0.4.0-2",
            "0.4.0-10",
            "0.4.0-alpha",
            "0.4.0-alpha9",
            "0.4.0-alpha10",
            "0.4.0-beta2",
            "0.4.0-rc9a",
            "0.4.0-rc10",
            "0.4.0-rc100",
            "0.4.0",
        ]
        .map(|text| Version::parse(text).unwrap());
        assert!(ordered.is_sorted_by(|a, b| release_order(a) < release_order(b)));
        let [dotted, plain] = ["0.4.0-rc.10", "0.4.0-rc10"].map(|it| Version::parse(it).unwrap());
        assert!(release_order(&dotted) == release_order(&plain));
    }
}
