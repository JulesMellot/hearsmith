//! Automatic updates from GitHub Releases.
//!
//! Flow, fully driven by the app and always behind a user click:
//!
//! 1. [`releases_url`] is fetched (once at startup, then at most once a day,
//!    with a single timer: no polling loop).
//! 2. [`parse_releases`] + [`pick_update`] decide whether a newer version
//!    exists for this channel (stable users only see stable releases; alpha
//!    / beta users also see pre-releases).
//! 3. The user is asked. On "Install", [`select_asset`] picks the installer
//!    or the portable archive matching how Hearsmith was installed, and the
//!    download is checked against the release's `SHA256SUMS.txt`
//!    ([`parse_sha256sums`], [`verify_sha256`]) before anything is run.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::fmt;

use serde::Deserialize;
use sha2::{Digest, Sha256};

/// GitHub repository the updates come from.
pub const REPOSITORY: &str = "JulesMellot/hearsmith";

/// Name of the checksum file attached to every release.
pub const CHECKSUMS_ASSET: &str = "SHA256SUMS.txt";

/// Minimum delay between two automatic checks.
pub const CHECK_INTERVAL_SECS: u64 = 24 * 60 * 60;

pub fn releases_url() -> String {
    format!("https://api.github.com/repos/{REPOSITORY}/releases?per_page=20")
}

pub fn user_agent() -> String {
    format!("Hearsmith/{}", crate::VERSION)
}

/// Should an automatic check run now?
pub fn check_due(last_check: Option<u64>, now: u64) -> bool {
    last_check.is_none_or(|t| now.saturating_sub(t) >= CHECK_INTERVAL_SECS || t > now)
}

// ---------------------------------------------------------------------------
// Versions

#[derive(Debug, Clone, PartialEq, Eq)]
enum PreId {
    Num(u64),
    Text(String),
}

/// Semantic version (`1.2.3`, `0.1.0-alpha.1`). Build metadata is ignored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pre: Vec<PreId>,
}

impl Version {
    /// Parses `1.2.3`, `v1.2.3`, `1.2.3-beta.2`, `1.2.3+build`.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().trim_start_matches(['v', 'V']);
        let text = text.split('+').next()?;
        let (core, pre) = match text.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (text, None),
        };
        let mut nums = core.split('.').map(|n| n.parse::<u64>().ok());
        let (major, minor, patch) = (nums.next()??, nums.next()??, nums.next()??);
        if nums.next().is_some() {
            return None;
        }
        let pre = match pre {
            None => Vec::new(),
            Some("") => return None,
            Some(p) => p
                .split('.')
                .map(|id| match id.parse::<u64>() {
                    Ok(n) => PreId::Num(n),
                    Err(_) => PreId::Text(id.to_owned()),
                })
                .collect(),
        };
        Some(Self { major, minor, patch, pre })
    }

    pub fn current() -> Self {
        Self::parse(crate::VERSION).expect("crate version is valid semver")
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch)).then_with(|| {
            match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => {
                    for (a, b) in self.pre.iter().zip(&other.pre) {
                        let o = match (a, b) {
                            (PreId::Num(x), PreId::Num(y)) => x.cmp(y),
                            (PreId::Num(_), PreId::Text(_)) => Ordering::Less,
                            (PreId::Text(_), PreId::Num(_)) => Ordering::Greater,
                            (PreId::Text(x), PreId::Text(y)) => x.cmp(y),
                        };
                        if o != Ordering::Equal {
                            return o;
                        }
                    }
                    self.pre.len().cmp(&other.pre.len())
                }
            }
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        for (i, id) in self.pre.iter().enumerate() {
            f.write_str(if i == 0 { "-" } else { "." })?;
            match id {
                PreId::Num(n) => write!(f, "{n}")?,
                PreId::Text(t) => f.write_str(t)?,
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Releases

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub version: Version,
    pub prerelease: bool,
    /// Release notes (Markdown).
    pub notes: String,
    pub page_url: String,
    pub assets: Vec<Asset>,
}

impl Release {
    pub fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets.iter().find(|a| a.name == name)
    }
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

/// Parses the GitHub "list releases" JSON. Drafts and tags that are not
/// valid versions are dropped.
pub fn parse_releases(json: &str) -> crate::Result<Vec<Release>> {
    let raw: Vec<GhRelease> =
        serde_json::from_str(json).map_err(|e| crate::Error::Invalid(format!("release list: {e}")))?;
    Ok(raw
        .into_iter()
        .filter(|r| !r.draft)
        .filter_map(|r| {
            let version = Version::parse(&r.tag_name)?;
            Some(Release {
                prerelease: r.prerelease || version.is_prerelease(),
                tag: r.tag_name,
                version,
                notes: r.body.unwrap_or_default(),
                page_url: r.html_url,
                assets: r
                    .assets
                    .into_iter()
                    .map(|a| Asset { name: a.name, url: a.browser_download_url, size: a.size })
                    .collect(),
            })
        })
        .collect())
}

/// The newest release strictly newer than `current`, if any.
///
/// Pre-releases are only offered to users already running a pre-release.
/// A version the user chose to skip is not offered again (a newer one will).
pub fn pick_update<'a>(current: &Version, releases: &'a [Release], skipped: Option<&str>) -> Option<&'a Release> {
    let allow_pre = current.is_prerelease();
    let skipped = skipped.and_then(Version::parse);
    releases
        .iter()
        .filter(|r| allow_pre || !r.prerelease)
        .filter(|r| r.version > *current)
        .filter(|r| skipped.as_ref() != Some(&r.version))
        .max_by(|a, b| a.version.cmp(&b.version))
}

/// How the running copy was installed, which decides what to download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    /// Per-user installer (`Hearsmith-Setup-<version>-<arch>.exe`).
    Installer,
    /// Portable zip (`Hearsmith-<version>-portable-<arch>.zip`), detected by
    /// a `portable` marker file next to the executable.
    Portable,
}

/// Marker file shipped in the portable zip.
pub const PORTABLE_MARKER: &str = "portable";

/// Expected asset name for a version, install kind and architecture
/// (`x64`, `arm64`).
pub fn asset_name(version: &Version, kind: InstallKind, arch: &str) -> String {
    match kind {
        InstallKind::Installer => format!("Hearsmith-Setup-{version}-{arch}.exe"),
        InstallKind::Portable => format!("Hearsmith-{version}-portable-{arch}.zip"),
    }
}

pub fn select_asset<'a>(release: &'a Release, kind: InstallKind, arch: &str) -> Option<&'a Asset> {
    release.asset(&asset_name(&release.version, kind, arch))
}

/// Parses a `sha256sum`-style file: `<64 hex>  <file name>` per line.
pub fn parse_sha256sums(text: &str) -> HashMap<String, [u8; 32]> {
    text.lines()
        .filter_map(|line| {
            let (hash, name) = line.trim().split_once(char::is_whitespace)?;
            let name = name.trim().trim_start_matches('*');
            Some((name.to_owned(), parse_hex32(hash)?))
        })
        .collect()
}

fn parse_hex32(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    sha256(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Checks a downloaded file against the release checksums. A file missing
/// from the list is rejected.
pub fn verify_sha256(bytes: &[u8], name: &str, sums: &HashMap<String, [u8; 32]>) -> bool {
    sums.get(name).is_some_and(|expected| *expected == sha256(bytes))
}

/// Only HTTPS downloads from GitHub are accepted.
pub fn is_trusted_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    host == "github.com" || host == "api.github.com" || host.ends_with(".githubusercontent.com")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn version_parsing() {
        assert_eq!(v("v1.2.3").to_string(), "1.2.3");
        assert_eq!(v("0.1.0-alpha.1").to_string(), "0.1.0-alpha.1");
        assert_eq!(v("1.0.0+build.5").to_string(), "1.0.0");
        assert!(Version::parse("1.2").is_none());
        assert!(Version::parse("1.2.3.4").is_none());
        assert!(Version::parse("1.2.3-").is_none());
        assert!(Version::parse("latest").is_none());
        assert!(Version::parse(crate::VERSION).is_some());
    }

    #[test]
    fn semver_ordering() {
        let ordered = [
            "0.1.0-alpha.1",
            "0.1.0-alpha.2",
            "0.1.0-alpha.10",
            "0.1.0-beta",
            "0.1.0-beta.2",
            "0.1.0-rc.1",
            "0.1.0",
            "0.1.1",
            "0.2.0",
            "1.0.0",
        ];
        for w in ordered.windows(2) {
            assert!(v(w[0]) < v(w[1]), "{} < {}", w[0], w[1]);
        }
    }

    const SAMPLE: &str = r#"[
      {"tag_name":"v0.3.0-beta.1","draft":false,"prerelease":true,"body":"beta","html_url":"https://github.com/x/y/releases/tag/v0.3.0-beta.1","assets":[]},
      {"tag_name":"v0.2.0","draft":false,"prerelease":false,"body":"New: things","html_url":"https://github.com/x/y/releases/tag/v0.2.0",
       "assets":[
         {"name":"Hearsmith-Setup-0.2.0-x64.exe","browser_download_url":"https://github.com/x/y/releases/download/v0.2.0/Hearsmith-Setup-0.2.0-x64.exe","size":123},
         {"name":"Hearsmith-0.2.0-portable-x64.zip","browser_download_url":"https://github.com/x/y/releases/download/v0.2.0/Hearsmith-0.2.0-portable-x64.zip","size":456},
         {"name":"SHA256SUMS.txt","browser_download_url":"https://github.com/x/y/releases/download/v0.2.0/SHA256SUMS.txt","size":10}
       ]},
      {"tag_name":"v9.9.9","draft":true,"prerelease":false,"assets":[]},
      {"tag_name":"nightly","draft":false,"prerelease":true,"assets":[]},
      {"tag_name":"v0.1.0","draft":false,"prerelease":false,"body":null,"html_url":"","assets":[]}
    ]"#;

    #[test]
    fn parses_github_json() {
        let r = parse_releases(SAMPLE).unwrap();
        assert_eq!(r.len(), 3, "draft and non-semver tags are dropped");
        assert_eq!(r[1].notes, "New: things");
        assert_eq!(r[1].assets.len(), 3);
        assert!(r[0].prerelease);
    }

    #[test]
    fn stable_users_get_stable_only() {
        let r = parse_releases(SAMPLE).unwrap();
        assert_eq!(pick_update(&v("0.1.0"), &r, None).unwrap().tag, "v0.2.0");
        assert!(pick_update(&v("0.2.0"), &r, None).is_none());
    }

    #[test]
    fn prerelease_users_get_prereleases() {
        let r = parse_releases(SAMPLE).unwrap();
        assert_eq!(pick_update(&v("0.1.0-alpha.1"), &r, None).unwrap().tag, "v0.3.0-beta.1");
    }

    #[test]
    fn skipped_version_is_not_offered() {
        let r = parse_releases(SAMPLE).unwrap();
        assert!(pick_update(&v("0.1.0"), &r, Some("0.2.0")).is_none());
        assert!(pick_update(&v("0.1.0"), &r, Some("v0.1.5")).is_some());
    }

    #[test]
    fn asset_selection() {
        let r = parse_releases(SAMPLE).unwrap();
        let rel = &r[1];
        assert_eq!(select_asset(rel, InstallKind::Installer, "x64").unwrap().size, 123);
        assert_eq!(select_asset(rel, InstallKind::Portable, "x64").unwrap().size, 456);
        assert!(select_asset(rel, InstallKind::Portable, "arm64").is_none());
    }

    #[test]
    fn checksums() {
        let data = b"hello";
        let hex = sha256_hex(data);
        assert_eq!(hex, "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824");
        let sums = parse_sha256sums(&format!("{hex}  a.zip\n{hex} *b.exe\ngarbage line\n"));
        assert!(verify_sha256(data, "a.zip", &sums));
        assert!(verify_sha256(data, "b.exe", &sums));
        assert!(!verify_sha256(b"tampered", "a.zip", &sums));
        assert!(!verify_sha256(data, "missing.zip", &sums));
    }

    #[test]
    fn only_github_https() {
        assert!(is_trusted_url("https://github.com/JulesMellot/hearsmith/releases/download/v1/x.zip"));
        assert!(is_trusted_url("https://objects.githubusercontent.com/abc"));
        assert!(is_trusted_url("https://api.github.com/repos/x/y/releases"));
        assert!(!is_trusted_url("http://github.com/x"));
        assert!(!is_trusted_url("https://github.com.evil.example/x"));
        assert!(!is_trusted_url("https://evil.example/github.com"));
    }

    #[test]
    fn check_schedule() {
        assert!(check_due(None, 100));
        assert!(!check_due(Some(100), 100 + 3600));
        assert!(check_due(Some(100), 100 + CHECK_INTERVAL_SECS));
        assert!(check_due(Some(10_000), 5), "clock went backwards");
    }
}
