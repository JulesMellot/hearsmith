//! Action journal: every change Hearsmith makes to the system goes through
//! here, together with the way to undo it.
//!
//! The journal is stored in `%APPDATA%\Hearsmith\journal.toml`. Each entry
//! records the action, the device it was made for, and the inverse action
//! (or nothing when the system was already in the requested state, in which
//! case undoing must leave it alone).

use std::path::Path;

use serde::{Deserialize, Serialize};

/// A change to the system. Executed by an [`Executor`] provided by the app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum SystemAction {
    /// Install a Microsoft Store app through winget.
    InstallStoreApp { store_id: String, name: String },
    /// Remove a Microsoft Store app through winget.
    UninstallStoreApp { store_id: String, name: String },
    /// Enable or disable a Bluetooth service (e.g. Hands-Free, 0x111E) on one
    /// device. Needs the elevated helper.
    SetBluetoothService { address: String, service: String, enabled: bool },
    /// Experimental (M3): drive the headset's A2DP node with the Hearsmith
    /// driver instead of the Windows one. Needs the elevated helper.
    UseA2dpDriver { address: String, enabled: bool },
    /// Windows test mode (loads test-signed drivers). Needs the elevated
    /// helper and a restart.
    SetTestSigning { enabled: bool },
}

impl SystemAction {
    /// The action that brings the system back to how it was before `self`.
    pub fn inverse(&self) -> SystemAction {
        match self.clone() {
            Self::InstallStoreApp { store_id, name } => Self::UninstallStoreApp { store_id, name },
            Self::UninstallStoreApp { store_id, name } => Self::InstallStoreApp { store_id, name },
            Self::SetBluetoothService { address, service, enabled } => {
                Self::SetBluetoothService { address, service, enabled: !enabled }
            }
            Self::UseA2dpDriver { address, enabled } => Self::UseA2dpDriver { address, enabled: !enabled },
            Self::SetTestSigning { enabled } => Self::SetTestSigning { enabled: !enabled },
        }
    }
}

/// Runs [`SystemAction`]s for real. Implemented by the app (and by mocks in
/// tests).
pub trait Executor {
    /// Is the system already in the state `action` would produce?
    fn is_in_effect(&mut self, action: &SystemAction) -> crate::Result<bool>;
    fn execute(&mut self, action: &SystemAction) -> crate::Result<()>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalEntry {
    pub id: u64,
    /// Unix time, seconds.
    pub timestamp: u64,
    pub device_id: String,
    pub action: SystemAction,
    /// How to revert. `None` when the action changed nothing.
    pub undo: Option<SystemAction>,
    pub undone: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Journal {
    pub entries: Vec<JournalEntry>,
}

impl Journal {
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

    fn next_id(&self) -> u64 {
        self.entries.iter().map(|e| e.id).max().unwrap_or(0) + 1
    }

    /// Runs `action` for `device_id` and records it.
    ///
    /// The entry is recorded only if the action succeeded (or was already in
    /// effect). Returns the id of the new entry.
    pub fn perform(
        &mut self,
        exec: &mut dyn Executor,
        device_id: &str,
        action: SystemAction,
        now: u64,
    ) -> crate::Result<u64> {
        let undo = if exec.is_in_effect(&action)? {
            None
        } else {
            exec.execute(&action)?;
            Some(action.inverse())
        };
        let id = self.next_id();
        self.entries.push(JournalEntry {
            id,
            timestamp: now,
            device_id: device_id.to_owned(),
            action,
            undo,
            undone: false,
        });
        Ok(id)
    }

    /// Changes made for this device that can still be reverted, newest first.
    pub fn undoable(&self, device_id: &str) -> impl Iterator<Item = &JournalEntry> {
        self.entries.iter().rev().filter(move |e| e.device_id == device_id && !e.undone && e.undo.is_some())
    }

    pub fn can_undo(&self, device_id: &str) -> bool {
        self.undoable(device_id).next().is_some()
    }

    /// "Put it back as it was": reverts every change made for this device,
    /// newest first. Stops at the first failure; the entries reverted so far
    /// stay marked as undone. Returns how many were reverted.
    pub fn undo_device(&mut self, exec: &mut dyn Executor, device_id: &str) -> crate::Result<usize> {
        let ids: Vec<u64> = self.undoable(device_id).map(|e| e.id).collect();
        let mut count = 0;
        for id in ids {
            self.undo_entry(exec, id)?;
            count += 1;
        }
        Ok(count)
    }

    /// Reverts a single entry.
    pub fn undo_entry(&mut self, exec: &mut dyn Executor, id: u64) -> crate::Result<()> {
        let entry = self
            .entries
            .iter_mut()
            .find(|e| e.id == id)
            .ok_or_else(|| crate::Error::Invalid(format!("no journal entry {id}")))?;
        if entry.undone {
            return Ok(());
        }
        if let Some(undo) = &entry.undo {
            exec.execute(undo)?;
        }
        entry.undone = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// Fake system: a set of "in effect" facts.
    #[derive(Default)]
    struct FakeSystem {
        installed: HashSet<String>,
        disabled_services: HashSet<(String, String)>,
        a2dp_driver: HashSet<String>,
        test_signing: bool,
        fail_next: bool,
        executed: Vec<SystemAction>,
    }

    impl Executor for FakeSystem {
        fn is_in_effect(&mut self, action: &SystemAction) -> crate::Result<bool> {
            Ok(match action {
                SystemAction::InstallStoreApp { store_id, .. } => self.installed.contains(store_id),
                SystemAction::UninstallStoreApp { store_id, .. } => !self.installed.contains(store_id),
                SystemAction::SetBluetoothService { address, service, enabled } => {
                    self.disabled_services.contains(&(address.clone(), service.clone())) != *enabled
                }
                SystemAction::UseA2dpDriver { address, enabled } => self.a2dp_driver.contains(address) == *enabled,
                SystemAction::SetTestSigning { enabled } => self.test_signing == *enabled,
            })
        }

        fn execute(&mut self, action: &SystemAction) -> crate::Result<()> {
            if std::mem::take(&mut self.fail_next) {
                return Err(crate::Error::System("boom".into()));
            }
            self.executed.push(action.clone());
            match action {
                SystemAction::InstallStoreApp { store_id, .. } => {
                    self.installed.insert(store_id.clone());
                }
                SystemAction::UninstallStoreApp { store_id, .. } => {
                    self.installed.remove(store_id);
                }
                SystemAction::SetBluetoothService { address, service, enabled } => {
                    let key = (address.clone(), service.clone());
                    if *enabled {
                        self.disabled_services.remove(&key);
                    } else {
                        self.disabled_services.insert(key);
                    }
                }
                SystemAction::UseA2dpDriver { address, enabled } => {
                    if *enabled {
                        self.a2dp_driver.insert(address.clone());
                    } else {
                        self.a2dp_driver.remove(address);
                    }
                }
                SystemAction::SetTestSigning { enabled } => self.test_signing = *enabled,
            }
            Ok(())
        }
    }

    fn install() -> SystemAction {
        SystemAction::InstallStoreApp { store_id: "9N0866FS04W8".into(), name: "Dolby Access".into() }
    }

    fn block_hfp() -> SystemAction {
        SystemAction::SetBluetoothService {
            address: "aa:bb:cc:dd:ee:ff".into(),
            service: "0000111e-0000-1000-8000-00805f9b34fb".into(),
            enabled: false,
        }
    }

    #[test]
    fn experimental_driver_undo_goes_newest_first() {
        let mut sys = FakeSystem::default();
        let mut j = Journal::default();
        let headset = "bt:aa:bb:cc:dd:ee:ff";
        j.perform(&mut sys, headset, SystemAction::SetTestSigning { enabled: true }, 1).unwrap();
        let driver = SystemAction::UseA2dpDriver { address: "aa:bb:cc:dd:ee:ff".into(), enabled: true };
        j.perform(&mut sys, headset, driver, 2).unwrap();
        assert!(sys.test_signing && sys.a2dp_driver.contains("aa:bb:cc:dd:ee:ff"));

        assert_eq!(j.undo_device(&mut sys, headset).unwrap(), 2);
        // Driver removed before test mode is switched off.
        assert!(matches!(sys.executed[2], SystemAction::UseA2dpDriver { enabled: false, .. }));
        assert_eq!(sys.executed[3], SystemAction::SetTestSigning { enabled: false });
        assert!(!sys.test_signing && sys.a2dp_driver.is_empty());
    }

    #[test]
    fn perform_then_undo_restores_state() {
        let mut sys = FakeSystem::default();
        let mut j = Journal::default();
        j.perform(&mut sys, "tv", install(), 1).unwrap();
        j.perform(&mut sys, "headset", block_hfp(), 2).unwrap();
        assert!(sys.installed.contains("9N0866FS04W8"));
        assert!(j.can_undo("tv"));

        assert_eq!(j.undo_device(&mut sys, "tv").unwrap(), 1);
        assert!(!sys.installed.contains("9N0866FS04W8"));
        // The other device is untouched.
        assert_eq!(sys.disabled_services.len(), 1);
        assert!(!j.can_undo("tv"));
        assert!(j.can_undo("headset"));
    }

    #[test]
    fn already_in_effect_is_recorded_without_undo() {
        let mut sys = FakeSystem::default();
        sys.installed.insert("9N0866FS04W8".into());
        let mut j = Journal::default();
        j.perform(&mut sys, "tv", install(), 1).unwrap();
        assert!(sys.executed.is_empty());
        assert!(!j.can_undo("tv"));
        // Undoing must not uninstall an app the user had before.
        j.undo_device(&mut sys, "tv").unwrap();
        assert!(sys.installed.contains("9N0866FS04W8"));
    }

    #[test]
    fn failed_action_is_not_recorded() {
        let mut sys = FakeSystem { fail_next: true, ..Default::default() };
        let mut j = Journal::default();
        assert!(j.perform(&mut sys, "tv", install(), 1).is_err());
        assert!(j.entries.is_empty());
    }

    #[test]
    fn undo_runs_newest_first() {
        let mut sys = FakeSystem::default();
        let mut j = Journal::default();
        j.perform(&mut sys, "h", block_hfp(), 1).unwrap();
        let dts = SystemAction::InstallStoreApp { store_id: "X".into(), name: "X".into() };
        j.perform(&mut sys, "h", dts, 2).unwrap();
        sys.executed.clear();
        j.undo_device(&mut sys, "h").unwrap();
        assert!(matches!(sys.executed[0], SystemAction::UninstallStoreApp { .. }));
        assert!(matches!(sys.executed[1], SystemAction::SetBluetoothService { enabled: true, .. }));
    }

    #[test]
    fn journal_round_trips() {
        let mut sys = FakeSystem::default();
        let mut j = Journal::default();
        j.perform(&mut sys, "h", block_hfp(), 42).unwrap();
        let text = toml::to_string_pretty(&j).unwrap();
        let back: Journal = toml::from_str(&text).unwrap();
        assert_eq!(back, j);
    }

    #[test]
    fn inverse_is_involutive() {
        for a in [install(), block_hfp()] {
            assert_eq!(a.inverse().inverse(), a);
        }
    }
}
