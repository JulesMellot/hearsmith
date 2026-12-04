//! Notification policy: one notification at a time, never the same one
//! twice in a session, never for a proposal the user turned down.

use std::collections::HashSet;

use crate::config::Config;
use crate::model::DeviceId;
use crate::rules::{Finding, ProposalKind};

type Key = (DeviceId, ProposalKind);

#[derive(Debug, Default)]
pub struct Notifier {
    showing: Option<Key>,
    already_shown: HashSet<Key>,
}

impl Notifier {
    pub fn new() -> Self {
        Self::default()
    }

    /// Picks the finding to notify about now, if any, and marks it as shown.
    /// Returns `None` while another notification is still on screen.
    pub fn next<'a>(&mut self, findings: &'a [Finding], config: &Config) -> Option<&'a Finding> {
        if self.showing.is_some() {
            return None;
        }
        let found = findings.iter().find(|f| {
            f.is_actionable(config)
                && f.proposal.is_some_and(|p| !self.already_shown.contains(&(f.device_id.clone(), p)))
        })?;
        let key = (found.device_id.clone(), found.proposal?);
        self.already_shown.insert(key.clone());
        self.showing = Some(key);
        Some(found)
    }

    /// The notification currently on screen, if any.
    pub fn showing(&self) -> Option<&(DeviceId, ProposalKind)> {
        self.showing.as_ref()
    }

    /// The notification went away (clicked, closed or timed out).
    pub fn dismissed(&mut self) {
        self.showing = None;
    }
}

/// Whether the tray icon should carry the "something to fix" badge.
pub fn needs_badge(findings: &[Finding], config: &Config) -> bool {
    findings.iter().any(|f| f.is_actionable(config))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::{FindingKind, Severity};

    fn f(dev: &str, p: ProposalKind) -> Finding {
        Finding {
            device_id: dev.into(),
            device_name: dev.into(),
            kind: FindingKind::AtmosAvailable,
            severity: Severity::Improvement,
            proposal: Some(p),
        }
    }

    #[test]
    fn one_at_a_time_and_never_twice() {
        let findings = vec![f("tv", ProposalKind::InstallDolbyAccess), f("bar", ProposalKind::InstallDolbyAccess)];
        let cfg = Config::default();
        let mut n = Notifier::new();
        assert_eq!(n.next(&findings, &cfg).unwrap().device_id, "tv");
        assert!(n.next(&findings, &cfg).is_none(), "one on screen already");
        n.dismissed();
        assert_eq!(n.next(&findings, &cfg).unwrap().device_id, "bar");
        n.dismissed();
        assert!(n.next(&findings, &cfg).is_none(), "nothing new");
    }

    #[test]
    fn declined_is_skipped() {
        let findings = vec![f("tv", ProposalKind::InstallDolbyAccess)];
        let mut cfg = Config::default();
        cfg.decline("tv", "TV", ProposalKind::InstallDolbyAccess);
        assert!(Notifier::new().next(&findings, &cfg).is_none());
        assert!(!needs_badge(&findings, &cfg));
    }

    #[test]
    fn badge_follows_actionable_findings() {
        let findings = vec![f("tv", ProposalKind::InstallDolbyAccess)];
        assert!(needs_badge(&findings, &Config::default()));
        assert!(!needs_badge(&[], &Config::default()));
    }
}
