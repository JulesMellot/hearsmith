//! Rules engine: turns device facts into findings ("what is wrong, in one
//! sentence") and proposals ("the one button that fixes it").
//!
//! The engine is pure: it never touches the system. Applying a proposal is
//! the job of [`crate::actions`].

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::model::{BluetoothFacts, Device, DeviceId, DeviceKind, HandsFreeState, HdmiFacts};

/// A fix Hearsmith can offer. Stored in the settings file when the user says
/// "no thanks", so it is never offered again for that device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProposalKind {
    /// Install Dolby Access from the Microsoft Store (winget).
    InstallDolbyAccess,
    /// Install DTS Sound Unbound from the Microsoft Store (winget).
    InstallDtsSoundUnbound,
    /// Disable the Hands-Free service of a Bluetooth headset.
    BlockHandsFree,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// Everything is fine.
    Ok,
    /// Something could be better (an optional upgrade is available).
    Improvement,
    /// Something is degraded right now.
    Problem,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FindingKind {
    /// HDMI output: nothing to improve.
    HdmiAllGood,
    /// HDMI output that only does stereo / PCM. Nothing to improve either.
    HdmiStereoOnly,
    /// Sink handles Dolby Atmos, Dolby Access is missing.
    AtmosAvailable,
    /// Sink handles Dolby Atmos and Dolby Access is installed.
    AtmosReady,
    /// Sink handles DTS:X, DTS Sound Unbound is missing.
    DtsxAvailable,
    /// Sink handles DTS:X and DTS Sound Unbound is installed.
    DtsxReady,
    /// The TV announces a format but Windows refuses to send it.
    FormatRefusedByWindows { format: &'static str },
    /// The TV / receiver could not be identified (no EDID).
    HdmiUnknownSink,
    /// Bluetooth: the headset fell back to phone quality because these apps
    /// use its microphone.
    HandsFreeActive { apps: Vec<String> },
    /// Bluetooth: Hands-Free is blocked by Hearsmith, music stays in high
    /// quality but the headset microphone is unavailable.
    HandsFreeBlocked,
    /// Bluetooth: nothing to report.
    BluetoothAllGood,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub device_id: DeviceId,
    pub device_name: String,
    pub kind: FindingKind,
    pub severity: Severity,
    pub proposal: Option<ProposalKind>,
}

impl Finding {
    /// Fluent message id of the human sentence describing this finding.
    pub fn message_id(&self) -> &'static str {
        match self.kind {
            FindingKind::HdmiAllGood => "finding-hdmi-all-good",
            FindingKind::HdmiStereoOnly => "finding-hdmi-stereo-only",
            FindingKind::AtmosAvailable => "finding-atmos-available",
            FindingKind::AtmosReady => "finding-atmos-ready",
            FindingKind::DtsxAvailable => "finding-dtsx-available",
            FindingKind::DtsxReady => "finding-dtsx-ready",
            FindingKind::FormatRefusedByWindows { .. } => "finding-format-refused",
            FindingKind::HdmiUnknownSink => "finding-hdmi-unknown-sink",
            FindingKind::HandsFreeActive { .. } => "finding-handsfree-active",
            FindingKind::HandsFreeBlocked => "finding-handsfree-blocked",
            FindingKind::BluetoothAllGood => "finding-bt-all-good",
        }
    }

    /// Whether this finding should light the badge / trigger a notification
    /// given the user's settings.
    pub fn is_actionable(&self, config: &Config) -> bool {
        match self.proposal {
            Some(p) => config.is_managed(&self.device_id) && !config.is_declined(&self.device_id, p),
            None => false,
        }
    }
}

/// Evaluates every rule against every device.
///
/// Findings are sorted most-severe first, then by device name, so the UI and
/// the notifier get a stable order.
pub fn evaluate(devices: &[Device]) -> Vec<Finding> {
    let mut out = Vec::new();
    for device in devices {
        match &device.kind {
            DeviceKind::HdmiOutput(facts) => hdmi_rules(device, facts, &mut out),
            DeviceKind::Bluetooth(facts) => bluetooth_rules(device, facts, &mut out),
        }
    }
    out.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| a.device_name.cmp(&b.device_name)));
    out
}

fn finding(device: &Device, kind: FindingKind, severity: Severity, proposal: Option<ProposalKind>) -> Finding {
    Finding { device_id: device.id.clone(), device_name: device.name.clone(), kind, severity, proposal }
}

fn hdmi_rules(device: &Device, facts: &HdmiFacts, out: &mut Vec<Finding>) {
    let Some(sink) = facts.sink_caps() else {
        out.push(finding(device, FindingKind::HdmiUnknownSink, Severity::Ok, None));
        return;
    };
    let before = out.len();

    // The TV says yes, Windows says no: usually a cable, a TV setting
    // ("Passthrough"/"Bitstream") or a driver issue. Guidance only.
    if let (Some(announced), Some(accepted)) = (facts.announced, facts.accepted) {
        let refused = [
            ("Dolby Digital Plus", announced.eac3 && !accepted.eac3),
            ("Dolby TrueHD", announced.truehd && !accepted.truehd),
            ("DTS-HD", announced.dts_hd && !accepted.dts_hd),
            ("Dolby Digital", announced.ac3 && !accepted.ac3),
            ("DTS", announced.dts && !accepted.dts),
        ];
        if let Some((format, _)) = refused.iter().find(|(_, r)| *r) {
            out.push(finding(device, FindingKind::FormatRefusedByWindows { format }, Severity::Problem, None));
        }
    }

    if sink.atmos {
        if facts.dolby_access_installed {
            out.push(finding(device, FindingKind::AtmosReady, Severity::Ok, None));
        } else {
            out.push(finding(
                device,
                FindingKind::AtmosAvailable,
                Severity::Improvement,
                Some(ProposalKind::InstallDolbyAccess),
            ));
        }
    }

    if sink.dtsx {
        if facts.dts_app_installed {
            out.push(finding(device, FindingKind::DtsxReady, Severity::Ok, None));
        } else {
            out.push(finding(
                device,
                FindingKind::DtsxAvailable,
                Severity::Improvement,
                Some(ProposalKind::InstallDtsSoundUnbound),
            ));
        }
    }

    if out.len() == before {
        let kind = if sink.has_any_bitstream() || sink.max_pcm_channels > 2 {
            FindingKind::HdmiAllGood
        } else {
            FindingKind::HdmiStereoOnly
        };
        out.push(finding(device, kind, Severity::Ok, None));
    }
}

fn bluetooth_rules(device: &Device, facts: &BluetoothFacts, out: &mut Vec<Finding>) {
    match facts.handsfree {
        HandsFreeState::Disabled => {
            out.push(finding(device, FindingKind::HandsFreeBlocked, Severity::Ok, None));
        }
        _ if facts.connected && !facts.mic_users.is_empty() => {
            let proposal = (facts.handsfree == HandsFreeState::Enabled).then_some(ProposalKind::BlockHandsFree);
            out.push(finding(
                device,
                FindingKind::HandsFreeActive { apps: facts.mic_users.clone() },
                Severity::Problem,
                proposal,
            ));
        }
        _ => out.push(finding(device, FindingKind::BluetoothAllGood, Severity::Ok, None)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AudioCaps;

    fn hdmi(facts: HdmiFacts) -> Device {
        Device { id: "hdmi-1".into(), name: "LG TV".into(), kind: DeviceKind::HdmiOutput(facts) }
    }

    fn bt(facts: BluetoothFacts) -> Device {
        Device { id: "bt:aa".into(), name: "Sonos Ace".into(), kind: DeviceKind::Bluetooth(facts) }
    }

    fn atmos_tv() -> AudioCaps {
        AudioCaps { ac3: true, eac3: true, atmos: true, truehd: true, max_pcm_channels: 8, ..Default::default() }
    }

    #[test]
    fn atmos_without_app_proposes_install() {
        let f = evaluate(&[hdmi(HdmiFacts { announced: Some(atmos_tv()), ..Default::default() })]);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].kind, FindingKind::AtmosAvailable);
        assert_eq!(f[0].proposal, Some(ProposalKind::InstallDolbyAccess));
    }

    #[test]
    fn atmos_with_app_is_ready() {
        let f = evaluate(&[hdmi(HdmiFacts {
            announced: Some(atmos_tv()),
            dolby_access_installed: true,
            ..Default::default()
        })]);
        assert_eq!(f[0].kind, FindingKind::AtmosReady);
        assert_eq!(f[0].proposal, None);
    }

    #[test]
    fn windows_refusing_a_format_is_reported_first() {
        let f = evaluate(&[hdmi(HdmiFacts {
            announced: Some(atmos_tv()),
            accepted: Some(AudioCaps { ac3: true, ..Default::default() }),
            ..Default::default()
        })]);
        assert_eq!(f[0].kind, FindingKind::FormatRefusedByWindows { format: "Dolby Digital Plus" });
        assert_eq!(f[0].severity, Severity::Problem);
        assert_eq!(f[1].kind, FindingKind::AtmosAvailable);
    }

    #[test]
    fn dtsx_proposes_dts_app() {
        let caps = AudioCaps { dts: true, dts_hd: true, dtsx: true, ..Default::default() };
        let f = evaluate(&[hdmi(HdmiFacts { announced: Some(caps), ..Default::default() })]);
        assert_eq!(f[0].proposal, Some(ProposalKind::InstallDtsSoundUnbound));
    }

    #[test]
    fn plain_monitor_is_stereo_only() {
        let caps = AudioCaps { max_pcm_channels: 2, ..Default::default() };
        let f = evaluate(&[hdmi(HdmiFacts { announced: Some(caps), ..Default::default() })]);
        assert_eq!(f[0].kind, FindingKind::HdmiStereoOnly);
    }

    #[test]
    fn no_edid_no_probe_is_unknown() {
        let f = evaluate(&[hdmi(HdmiFacts::default())]);
        assert_eq!(f[0].kind, FindingKind::HdmiUnknownSink);
    }

    #[test]
    fn mic_user_triggers_handsfree_proposal() {
        let f = evaluate(&[bt(BluetoothFacts {
            connected: true,
            handsfree: HandsFreeState::Enabled,
            mic_users: vec!["Discord".into()],
            ..Default::default()
        })]);
        assert_eq!(f[0].kind, FindingKind::HandsFreeActive { apps: vec!["Discord".into()] });
        assert_eq!(f[0].proposal, Some(ProposalKind::BlockHandsFree));
    }

    #[test]
    fn blocked_handsfree_is_reported_as_ok() {
        let f = evaluate(&[bt(BluetoothFacts {
            connected: true,
            handsfree: HandsFreeState::Disabled,
            mic_users: vec!["Discord".into()],
            ..Default::default()
        })]);
        assert_eq!(f[0].kind, FindingKind::HandsFreeBlocked);
    }

    #[test]
    fn unknown_handsfree_state_reports_without_button() {
        let f =
            evaluate(&[bt(BluetoothFacts { connected: true, mic_users: vec!["Zoom".into()], ..Default::default() })]);
        assert_eq!(f[0].proposal, None);
    }

    #[test]
    fn problems_sort_before_improvements() {
        let f = evaluate(&[
            hdmi(HdmiFacts { announced: Some(atmos_tv()), ..Default::default() }),
            bt(BluetoothFacts {
                connected: true,
                handsfree: HandsFreeState::Enabled,
                mic_users: vec!["Teams".into()],
                ..Default::default()
            }),
        ]);
        assert_eq!(f[0].severity, Severity::Problem);
        assert_eq!(f[1].severity, Severity::Improvement);
    }

    #[test]
    fn declined_or_unmanaged_is_not_actionable() {
        let f = evaluate(&[hdmi(HdmiFacts { announced: Some(atmos_tv()), ..Default::default() })]);
        let mut cfg = Config::default();
        assert!(f[0].is_actionable(&cfg));
        cfg.decline("hdmi-1", "LG TV", ProposalKind::InstallDolbyAccess);
        assert!(!f[0].is_actionable(&cfg));

        let mut cfg = Config::default();
        cfg.set_managed("hdmi-1", "LG TV", false);
        assert!(!f[0].is_actionable(&cfg));
    }
}
