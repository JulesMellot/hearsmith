//! User settings, stored as TOML in `%APPDATA%\Hearsmith\config.toml`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::rules::ProposalKind;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Language chosen in the settings (`"fr"`, `"en"`...). `None` follows Windows.
    pub language: Option<String>,
    pub updates: UpdateSettings,
    /// Devices Hearsmith has seen, keyed by [`crate::model::DeviceId`].
    pub devices: BTreeMap<String, DeviceSettings>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateSettings {
    /// Look for a new version at startup and once a day.
    pub automatic_check: bool,
    /// Unix time of the last successful check.
    pub last_check: Option<u64>,
    /// Version the user chose to skip.
    pub skipped_version: Option<String>,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self { automatic_check: true, last_check: None, skipped_version: None }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceSettings {
    /// Last known name, so the file stays readable.
    pub name: String,
    /// "Manage this device". Unmanaged devices are listed but never get
    /// notifications nor fixes.
    pub managed: bool,
    /// Proposals the user turned down for this device.
    pub declined: BTreeSet<ProposalKind>,
}

impl Default for DeviceSettings {
    fn default() -> Self {
        Self { name: String::new(), managed: true, declined: BTreeSet::new() }
    }
}

impl Config {
    /// Loads the settings. A missing file gives the defaults; a corrupted
    /// file is an error so we never silently overwrite the user's choices.
    pub fn load(path: &Path) -> crate::Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => Ok(toml::from_str(&text)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self, path: &Path) -> crate::Result<()> {
        let text = toml::to_string_pretty(self)?;
        crate::paths::write_atomic(path, text.as_bytes())?;
        Ok(())
    }

    fn device_mut(&mut self, id: &str, name: &str) -> &mut DeviceSettings {
        let entry = self.devices.entry(id.to_owned()).or_default();
        if !name.is_empty() {
            entry.name = name.to_owned();
        }
        entry
    }

    pub fn is_managed(&self, id: &str) -> bool {
        self.devices.get(id).is_none_or(|d| d.managed)
    }

    pub fn set_managed(&mut self, id: &str, name: &str, managed: bool) {
        self.device_mut(id, name).managed = managed;
    }

    pub fn is_declined(&self, id: &str, proposal: ProposalKind) -> bool {
        self.devices.get(id).is_some_and(|d| d.declined.contains(&proposal))
    }

    /// Remembers that the user said "no thanks" for this device.
    pub fn decline(&mut self, id: &str, name: &str, proposal: ProposalKind) {
        self.device_mut(id, name).declined.insert(proposal);
    }

    /// Accepting a proposal later (from the device screen) clears the refusal.
    pub fn clear_decline(&mut self, id: &str, proposal: ProposalKind) {
        if let Some(d) = self.devices.get_mut(id) {
            d.declined.remove(&proposal);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_gives_defaults() {
        let cfg = Config::load(Path::new("/definitely/not/here.toml")).unwrap();
        assert_eq!(cfg, Config::default());
        assert!(cfg.updates.automatic_check);
    }

    #[test]
    fn round_trip_through_toml() {
        let mut cfg = Config { language: Some("fr".into()), ..Default::default() };
        cfg.decline("{0.0.0.00000000}.{abc}", "LG TV", ProposalKind::InstallDolbyAccess);
        cfg.set_managed("bt:aa:bb:cc:dd:ee:ff", "Sonos Ace", false);

        let dir = std::env::temp_dir().join(format!("hearsmith-test-{}", std::process::id()));
        let path = dir.join("config.toml");
        cfg.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("install-dolby-access"), "{text}");
        let back = Config::load(&path).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(back, cfg);
    }

    #[test]
    fn partial_file_keeps_defaults() {
        let cfg: Config = toml::from_str("language = \"en\"\n[devices.x]\nname = \"TV\"\n").unwrap();
        assert!(cfg.updates.automatic_check);
        assert!(cfg.devices["x"].managed);
    }

    #[test]
    fn decline_is_per_device() {
        let mut cfg = Config::default();
        cfg.decline("a", "A", ProposalKind::BlockHandsFree);
        assert!(cfg.is_declined("a", ProposalKind::BlockHandsFree));
        assert!(!cfg.is_declined("b", ProposalKind::BlockHandsFree));
        cfg.clear_decline("a", ProposalKind::BlockHandsFree);
        assert!(!cfg.is_declined("a", ProposalKind::BlockHandsFree));
    }
}
