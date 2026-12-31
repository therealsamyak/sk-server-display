//! Discover public GitHub releases and select the package for this device.

use std::time::Duration;

use anyhow::{Context as _, ensure};
use semver::Version;
use serde::{Deserialize, de::DeserializeOwned};
use ureq::{Agent, Body, http::Response};

const RELEASE_API: &str = "https://api.github.com/repos/therealsamyak/sk-server-display/releases";
const RELEASE_DOWNLOADS: &str =
    "https://github.com/therealsamyak/sk-server-display/releases/download";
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
    agent: Agent,
}

impl ReleaseUpdate {
    /// Open the selected release binary for streaming verification.
    pub(crate) fn download_release_asset(&self) -> anyhow::Result<Response<Body>> {
        self.agent
            .get(&self.url)
            .call()
            .context("Could not download the release build.")
    }
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<GithubAsset>,
}

#[derive(Deserialize)]
struct GithubAsset {
    name: String,
    size: u64,
    digest: Option<String>,
}

/// Check GitHub for an anonymous public release that updates the installed build.
/// `release_candidates` also offers versions that GitHub marks as prereleases.
pub(crate) fn check_display_release(release_candidates: bool) -> anyhow::Result<ReleaseCheck> {
    #[cfg(debug_assertions)]
    let fixture = std::env::var("STATUS_DISPLAY_UPDATE_FIXTURE_PORT")
        .ok()
        .and_then(|port| port.parse::<u16>().ok())
        .map(|port| format!("http://127.0.0.1:{port}"));
    #[cfg(not(debug_assertions))]
    let fixture: Option<String> = None;
    let endpoints = fixture
        .as_ref()
        .map(|root| (format!("{root}/releases"), format!("{root}/download")));
    let (api, downloads) = endpoints
        .as_ref()
        .map_or((RELEASE_API, RELEASE_DOWNLOADS), |(api, downloads)| {
            (api, downloads)
        });
    let agent = Agent::config_builder()
        .https_only(fixture.is_none())
        .proxy(None)
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_recv_response(Some(Duration::from_secs(10)))
        .timeout_recv_body(Some(Duration::from_secs(120)))
        .max_redirects(4)
        .user_agent(concat!("ServerStatusDisplay/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let current =
        Version::parse(env!("CARGO_PKG_VERSION")).context("Invalid installed version.")?;
    let asset = asset_name(std::env::consts::OS, std::env::consts::ARCH);
    let release = if release_candidates {
        newest_release(&agent, api)?
    } else {
        latest_stable_release(&agent, api)?
    };
    select_release_update(agent, release, downloads, &current, &asset)
}

fn asset_name(os: &str, arch: &str) -> String {
    let extension = if os == "windows" { ".exe" } else { "" };
    format!("server-status-display-{os}-{arch}{extension}")
}

/// The release that GitHub marks as latest, which is never a release candidate.
fn latest_stable_release(agent: &Agent, api: &str) -> anyhow::Result<Option<GithubRelease>> {
    let release = read_github_releases::<GithubRelease>(agent, &format!("{api}/latest"))?;
    Ok(release.filter(|release| !release.draft && !release.prerelease))
}

/// The highest version among the recent releases, including release candidates.
fn newest_release(agent: &Agent, api: &str) -> anyhow::Result<Option<GithubRelease>> {
    let releases =
        read_github_releases::<Vec<GithubRelease>>(agent, &format!("{api}?per_page=20"))?;
    Ok(releases
        .into_iter()
        .flatten()
        .filter(|release| !release.draft)
        .filter_map(|release| Some((release_version(&release).ok()?, release)))
        .max_by(|(a, _), (b, _)| compare_release_versions(a, b))
        .map(|(_, release)| release))
}

/// Compare two release versions, ordering numeric runs inside prerelease
/// identifiers numerically so `0.4.0-rc10`, `0.4.0-rc.10`, and `0.4.0-beta10`
/// all sort after `rc9` and `beta9`.
fn compare_release_versions(a: &Version, b: &Version) -> std::cmp::Ordering {
    use std::cmp::Ordering;

    (a.major, a.minor, a.patch)
        .cmp(&(b.major, b.minor, b.patch))
        .then_with(|| match (a.pre.is_empty(), b.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => {
                prerelease_tokens(a.pre.as_str()).cmp(prerelease_tokens(b.pre.as_str()))
            }
        })
}

#[derive(Debug, Eq)]
enum PrereleaseToken<'a> {
    Number(&'a str),
    Text(&'a str),
}

impl PartialEq for PrereleaseToken<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl PartialOrd for PrereleaseToken<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for PrereleaseToken<'_> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;

        match (self, other) {
            (Self::Number(lhs), Self::Number(rhs)) => {
                let lhs = trim_leading_zeros(lhs);
                let rhs = trim_leading_zeros(rhs);
                lhs.len().cmp(&rhs.len()).then_with(|| lhs.cmp(rhs))
            }
            // SemVer 2.0.0: numeric identifiers sort before non-numeric ones.
            (Self::Number(_), Self::Text(_)) => Ordering::Less,
            (Self::Text(_), Self::Number(_)) => Ordering::Greater,
            (Self::Text(lhs), Self::Text(rhs)) => lhs.cmp(rhs),
        }
    }
}

fn trim_leading_zeros(digits: &str) -> &str {
    let trimmed = digits.trim_start_matches('0');
    if trimmed.is_empty() { "0" } else { trimmed }
}

fn prerelease_tokens(pre: &str) -> impl Iterator<Item = PrereleaseToken<'_>> {
    pre.split('.').flat_map(split_prerelease_id)
}

fn split_prerelease_id(mut id: &str) -> impl Iterator<Item = PrereleaseToken<'_>> {
    std::iter::from_fn(move || {
        if id.is_empty() {
            return None;
        }
        let is_digit = id.as_bytes()[0].is_ascii_digit();
        let split = id
            .bytes()
            .position(|byte| byte.is_ascii_digit() != is_digit)
            .unwrap_or(id.len());
        let (head, tail) = id.split_at(split);
        id = tail;
        Some(if is_digit {
            PrereleaseToken::Number(head)
        } else {
            PrereleaseToken::Text(head)
        })
    })
}

fn release_version(release: &GithubRelease) -> anyhow::Result<Version> {
    let tag = &release.tag_name;
    Version::parse(tag.strip_prefix('v').unwrap_or(tag))
        .context("The release tag is not a version number.")
}

/// Read a GitHub releases URL. A private or empty repository gives no value.
fn read_github_releases<T: DeserializeOwned>(
    agent: &Agent,
    url: &str,
) -> anyhow::Result<Option<T>> {
    let mut response = match agent
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call()
    {
        Ok(response) => response,
        Err(ureq::Error::StatusCode(404)) => return Ok(None),
        Err(error) => return Err(error).context("Could not check GitHub for updates."),
    };
    response
        .body_mut()
        .with_config()
        .limit(4 * 1024 * 1024)
        .read_json()
        .map(Some)
        .context("Could not read the latest release.")
}

fn select_release_update(
    agent: Agent,
    release: Option<GithubRelease>,
    downloads: &str,
    installed: &Version,
    asset: &str,
) -> anyhow::Result<ReleaseCheck> {
    let Some(release) = release else {
        return Ok(ReleaseCheck::Unavailable);
    };
    let version = release_version(&release)?;
    let tag = &release.tag_name;
    if compare_release_versions(&version, installed).is_le() {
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
        url: format!("{downloads}/{tag}/{asset}"),
        agent,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{
        io::{BufRead as _, BufReader, ErrorKind, Read as _, Write as _},
        net::TcpListener,
        thread,
        time::Instant,
    };

    fn mocked_release(
        status: &str,
        body: serde_json::Value,
        version: &str,
        release_candidates: bool,
    ) -> anyhow::Result<ReleaseCheck> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let root = format!("http://{}", listener.local_addr().unwrap());
        let wire = body.to_string();
        let status = status.to_owned();
        let server = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "mock client did not connect");
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => panic!("mock listener failed: {error}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut request = BufReader::new((&mut stream).take(16 * 1024));
            let mut line = String::new();
            request.read_line(&mut line).unwrap();
            let path = if release_candidates {
                "GET /releases?per_page=20 "
            } else {
                "GET /releases/latest "
            };
            assert!(line.starts_with(path), "{line}");
            while line != "\r\n" {
                line.clear();
                assert_ne!(
                    request.read_line(&mut line).unwrap(),
                    0,
                    "incomplete mock request"
                );
            }
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{wire}",
                wire.len()
            ).unwrap();
        });
        let agent: Agent = Agent::config_builder()
            .proxy(None)
            .timeout_global(Some(Duration::from_secs(3)))
            .build()
            .into();
        let api = format!("{root}/releases");
        let release = if release_candidates {
            newest_release(&agent, &api)
        } else {
            latest_stable_release(&agent, &api)
        };
        let result = release.and_then(|release| {
            select_release_update(
                agent,
                release,
                &format!("{root}/download"),
                &Version::parse(version).unwrap(),
                &asset_name("windows", "aarch64"),
            )
        });
        server.join().unwrap();
        result
    }

    #[test]
    fn selects_only_the_matching_newer_asset() {
        let digest = "f".repeat(64);
        let release = json!({"tag_name": "v0.12.0", "draft": false, "prerelease": false, "assets": [
            {"name": "server-status-display-windows-x86_64.exe", "size": 10, "digest": format!("sha256:{digest}")},
            {"name": "server-status-display-windows-aarch64.exe", "size": 20, "digest": format!("sha256:{digest}")}
        ]});
        let ReleaseCheck::Available(update) =
            mocked_release("200 OK", release.clone(), "0.9.0", false).unwrap()
        else {
            panic!("expected an available ARM64 update");
        };
        assert_eq!(update.version, Version::new(0, 12, 0));
        assert_eq!(update.sha256, digest);
        assert_eq!(update.size, 20);
        assert!(
            update
                .url
                .ends_with("/v0.12.0/server-status-display-windows-aarch64.exe")
        );
        assert!(matches!(
            mocked_release("200 OK", release, "0.12.0", false).unwrap(),
            ReleaseCheck::Current
        ));
    }

    #[test]
    fn reports_an_unavailable_private_release() {
        assert!(matches!(
            mocked_release(
                "404 Not Found",
                json!({"message": "Not Found"}),
                "0.1.0",
                false
            )
            .unwrap(),
            ReleaseCheck::Unavailable
        ));
    }

    #[test]
    fn offers_release_candidates_only_when_asked() {
        let release = |tag: &str, draft: bool| {
            json!({"tag_name": tag, "draft": draft, "prerelease": tag.contains('-'), "assets": [
                {"name": "server-status-display-windows-aarch64.exe", "size": 20,
                 "digest": format!("sha256:{}", "a".repeat(64))}
            ]})
        };
        // GitHub sorts by date, so an old version line can come first.
        let releases = json!([
            release("v0.2.3", false),
            release("v0.4.0-rc1", true),
            release("nightly", false),
            release("v0.3.0-rc2", false),
            release("v0.3.0-rc3", false),
        ]);
        let offered = |releases: &serde_json::Value, installed| match mocked_release(
            "200 OK",
            releases.clone(),
            installed,
            true,
        )
        .unwrap()
        {
            ReleaseCheck::Available(update) => Some(update.version.to_string()),
            _ => None,
        };
        assert_eq!(offered(&releases, "0.2.2").as_deref(), Some("0.3.0-rc3"));
        assert_eq!(
            offered(&releases, "0.3.0-rc2").as_deref(),
            Some("0.3.0-rc3")
        );
        assert_eq!(offered(&releases, "0.3.0-rc3"), None);
        // The final version replaces its release candidates.
        let releases = json!([release("v0.3.0", false), release("v0.3.0-rc3", false)]);
        assert_eq!(offered(&releases, "0.3.0-rc3").as_deref(), Some("0.3.0"));

        // Multi-digit rc numbers order numerically after rc9, with or without a dot.
        let releases = json!([
            release("v0.4.0-rc9", false),
            release("v0.4.0-rc10", false),
            release("v0.4.0-rc11", false),
        ]);
        assert_eq!(
            offered(&releases, "0.4.0-rc9").as_deref(),
            Some("0.4.0-rc11")
        );
        assert_eq!(
            offered(&releases, "0.4.0-rc10").as_deref(),
            Some("0.4.0-rc11")
        );
        assert_eq!(offered(&releases, "0.4.0-rc11"), None);
        let dotted = json!([release("v0.4.0-rc9", false), release("v0.4.0-rc.10", false),]);
        assert_eq!(
            offered(&dotted, "0.4.0-rc9").as_deref(),
            Some("0.4.0-rc.10")
        );
        let releases = json!([release("v0.4.0", false), release("v0.4.0-rc10", false)]);
        assert_eq!(offered(&releases, "0.4.0-rc10").as_deref(), Some("0.4.0"));

        let candidate = release("v0.3.0-rc3", false);
        assert!(matches!(
            mocked_release("200 OK", candidate, "0.2.2", false).unwrap(),
            ReleaseCheck::Unavailable
        ));
        assert!(matches!(
            mocked_release("200 OK", json!([]), "0.2.2", true).unwrap(),
            ReleaseCheck::Unavailable
        ));
    }

    #[test]
    fn prerelease_version_comparison_is_a_strict_total_order() {
        let ordered = [
            "0.3.0-rc9",
            "0.3.0-rc9.1",
            "0.3.0-rc10",
            "0.3.0",
            "0.4.0-1",
            "0.4.0-2",
            "0.4.0-10",
            "0.4.0-alpha",
            "0.4.0-alpha1",
            "0.4.0-alpha9",
            "0.4.0-alpha10",
            "0.4.0-alpha.beta",
            "0.4.0-beta2",
            "0.4.0-beta9",
            "0.4.0-beta10",
            "0.4.0-rc1",
            "0.4.0-rc9",
            "0.4.0-rc9a",
            "0.4.0-rc10",
            "0.4.0-rc11",
            "0.4.0-rc100",
            "0.4.0",
        ]
        .map(|text| Version::parse(text).unwrap());

        for (i, left) in ordered.iter().enumerate() {
            assert_eq!(
                compare_release_versions(left, left),
                std::cmp::Ordering::Equal,
                "{left} must equal itself"
            );
            for (j, right) in ordered.iter().enumerate() {
                let expected = i.cmp(&j);
                assert_eq!(
                    compare_release_versions(left, right),
                    expected,
                    "expected {left} {expected:?} {right}"
                );
            }
        }

        // Dotted and undotted rc numbers map to the same precedence.
        assert_eq!(
            compare_release_versions(
                &Version::parse("0.4.0-rc.10").unwrap(),
                &Version::parse("0.4.0-rc10").unwrap(),
            ),
            std::cmp::Ordering::Equal
        );
        assert_eq!(
            compare_release_versions(
                &Version::parse("0.4.0-rc9").unwrap(),
                &Version::parse("0.4.0-rc.10").unwrap(),
            ),
            std::cmp::Ordering::Less
        );
    }

    #[test]
    fn rejects_a_newer_asset_without_a_trusted_digest() {
        let release = json!({"tag_name": "v1.0.0", "draft": false, "prerelease": false, "assets": [
            {"name": "server-status-display-windows-aarch64.exe", "size": 20, "digest": null}
        ]});
        let Err(error) = mocked_release("200 OK", release, "0.1.0", false) else {
            panic!("expected a missing digest error");
        };
        assert!(error.to_string().contains("SHA-256"));
    }
}
