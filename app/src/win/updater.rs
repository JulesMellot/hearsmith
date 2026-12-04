//! Downloads and applies updates published on GitHub Releases.
//!
//! The decision logic (versions, channels, checksums) lives in
//! `hearsmith_core::update`; this file only does the I/O. Every download is
//! verified against the release's `SHA256SUMS.txt` before being used.

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::process::Command;

use hearsmith_core::platform::windows::http;
use hearsmith_core::update::{self, CHECKSUMS_ASSET, InstallKind, PORTABLE_MARKER, Release, Version};
use hearsmith_core::{Error, Result};

pub enum CheckResult {
    UpToDate,
    Available(Box<Release>),
    Failed(String),
}

/// Asks GitHub for the list of releases (blocking: call from a thread).
pub fn check(skipped: Option<&str>) -> CheckResult {
    let body = match http::get(&update::releases_url(), "application/vnd.github+json") {
        Ok(b) => b,
        Err(e) => return CheckResult::Failed(e.to_string()),
    };
    let releases = match update::parse_releases(&String::from_utf8_lossy(&body)) {
        Ok(r) => r,
        Err(e) => return CheckResult::Failed(e.to_string()),
    };
    match update::pick_update(&Version::current(), &releases, skipped) {
        Some(r) => CheckResult::Available(Box::new(r.clone())),
        None => CheckResult::UpToDate,
    }
}

/// Files of the experimental driver package (`a2dp/` in the portable zip).
const A2DP_FILES: [&str; 5] = [
    "hearsmith_a2dp.inf",
    "hearsmith_a2dp.sys",
    "hearsmith_a2dp.cat",
    "hearsmith_a2dp.cer",
    "hearsmith-a2dp-service.exe",
];

fn exe_dir() -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    exe.parent().map(Path::to_path_buf).ok_or_else(|| Error::Invalid("no exe directory".into()))
}

pub fn install_kind() -> InstallKind {
    match exe_dir() {
        Ok(dir) if dir.join(PORTABLE_MARKER).exists() => InstallKind::Portable,
        _ => InstallKind::Installer,
    }
}

pub fn arch() -> &'static str {
    if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" }
}

/// Removes the `*.old` files left by a portable update.
pub fn cleanup_old_files() {
    if let Ok(dir) = exe_dir()
        && let Ok(entries) = std::fs::read_dir(dir)
    {
        for e in entries.flatten() {
            if e.path().extension().is_some_and(|x| x == "old") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

fn download_verified(release: &Release, kind: InstallKind) -> Result<(String, Vec<u8>)> {
    let asset = update::select_asset(release, kind, arch())
        .ok_or_else(|| Error::Invalid(format!("no {kind:?} package for {} in {}", arch(), release.tag)))?;
    let sums_asset = release.asset(CHECKSUMS_ASSET).ok_or_else(|| Error::Invalid("release has no checksums".into()))?;
    let sums =
        update::parse_sha256sums(&String::from_utf8_lossy(&http::get(&sums_asset.url, "application/octet-stream")?));
    let data = http::get(&asset.url, "application/octet-stream")?;
    if !update::verify_sha256(&data, &asset.name, &sums) {
        return Err(Error::Invalid(format!("checksum mismatch for {}", asset.name)));
    }
    Ok((asset.name.clone(), data))
}

/// Downloads, verifies and starts the update. On success the caller must
/// quit right away: the installer (or the new portable executable) takes
/// over and starts Hearsmith again.
pub fn download_and_apply(release: &Release) -> Result<()> {
    let kind = install_kind();
    let (name, data) = download_verified(release, kind)?;
    match kind {
        InstallKind::Installer => {
            let path = std::env::temp_dir().join(&name);
            std::fs::write(&path, &data)?;
            // Per-user installer: no permission prompt. It relaunches
            // Hearsmith when done (see packaging/inno/hearsmith.iss).
            Command::new(&path)
                .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CLOSEAPPLICATIONS"])
                .spawn()?;
        }
        InstallKind::Portable => {
            let dir = exe_dir()?;
            let mut archive =
                zip::ZipArchive::new(Cursor::new(data)).map_err(|e| Error::Invalid(format!("zip: {e}")))?;
            let mut files = Vec::new();
            for wanted in ["hearsmith.exe", "hearsmith-helper.exe"] {
                let mut entry = archive.by_name(wanted).map_err(|e| Error::Invalid(format!("{wanted}: {e}")))?;
                let mut bytes = Vec::new();
                entry.read_to_end(&mut bytes)?;
                files.push((wanted, bytes));
            }
            // Experimental driver package (optional): fixed names only.
            let mut a2dp = Vec::new();
            for wanted in A2DP_FILES {
                if let Ok(mut entry) = archive.by_name(&format!("a2dp/{wanted}")) {
                    let mut bytes = Vec::new();
                    entry.read_to_end(&mut bytes)?;
                    a2dp.push((wanted, bytes));
                }
            }
            // A running executable can be renamed but not overwritten.
            for (wanted, bytes) in &files {
                let target = dir.join(wanted);
                if target.exists() {
                    std::fs::rename(&target, target.with_extension("exe.old"))?;
                }
                std::fs::write(&target, bytes)?;
            }
            if !a2dp.is_empty() {
                let sub = dir.join("a2dp");
                std::fs::create_dir_all(&sub)?;
                for (wanted, bytes) in &a2dp {
                    std::fs::write(sub.join(wanted), bytes)?;
                }
            }
            Command::new(dir.join("hearsmith.exe")).arg("--after-update").spawn()?;
        }
    }
    Ok(())
}
