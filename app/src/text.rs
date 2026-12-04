//! Turns findings and facts into the sentences the user reads.
//!
//! Platform-independent so it can be unit-tested anywhere.

use hearsmith_core::i18n::{FluentArgs, FluentValue, Localizer};
use hearsmith_core::model::{AudioCaps, Device, DeviceKind, HandsFreeState};
use hearsmith_core::rules::{Finding, FindingKind, ProposalKind, Severity};

/// Human name of an audio output: Windows appends the driver in
/// parentheses (`LG TV (NVIDIA High Definition Audio)` → `LG TV`).
pub fn short_name(endpoint_name: &str) -> String {
    let trimmed = endpoint_name.trim();
    if trimmed.ends_with(')')
        && let Some(i) = trimmed.rfind(" (")
        && i > 0
    {
        return trimmed[..i].trim().to_owned();
    }
    trimmed.to_owned()
}

/// The one-sentence explanation of a finding.
pub fn sentence(loc: &Localizer, finding: &Finding) -> String {
    let mut args = FluentArgs::new();
    args.set("device", FluentValue::from(finding.device_name.clone()));
    match &finding.kind {
        FindingKind::HandsFreeActive { apps } => {
            args.set("apps", FluentValue::from(loc.list(apps)));
        }
        FindingKind::FormatRefusedByWindows { format } => {
            args.set("format", FluentValue::from(*format));
        }
        _ => {}
    }
    loc.format(finding.message_id(), Some(&args))
}

pub fn status_label(loc: &Localizer, severity: Severity) -> String {
    loc.text(match severity {
        Severity::Ok => "overview-status-ok",
        Severity::Improvement => "overview-status-improvement",
        Severity::Problem => "overview-status-problem",
    })
}

fn proposal_id(p: ProposalKind) -> &'static str {
    match p {
        ProposalKind::InstallDolbyAccess => "proposal-install-dolby-access",
        ProposalKind::InstallDtsSoundUnbound => "proposal-install-dts-sound-unbound",
        ProposalKind::BlockHandsFree => "proposal-block-hands-free",
    }
}

/// Label of the "fix" button for a proposal.
pub fn proposal_label(loc: &Localizer, p: ProposalKind) -> String {
    loc.text(proposal_id(p))
}

/// One-line note under the "fix" button.
pub fn proposal_note(loc: &Localizer, p: ProposalKind) -> String {
    loc.text(&format!("{}-note", proposal_id(p)))
}

fn caps_list(loc: &Localizer, caps: &AudioCaps) -> String {
    let names = hearsmith_hdmi::caps_names(caps);
    if names.is_empty() { loc.text("details-none") } else { names.join(", ") }
}

/// Technical details, folded under "Details".
pub fn details(loc: &Localizer, device: &Device) -> String {
    let mut lines = Vec::new();
    match &device.kind {
        DeviceKind::HdmiOutput(f) => {
            match &f.announced {
                Some(caps) => {
                    lines.push(loc.format1("details-announced", "formats", caps_list(loc, caps)));
                    if caps.max_pcm_channels > 2 {
                        lines.push(loc.format1("details-pcm-channels", "channels", caps.max_pcm_channels.to_string()));
                    }
                }
                None => lines.push(loc.text("details-no-edid")),
            }
            match &f.accepted {
                Some(caps) => lines.push(loc.format1("details-accepted", "formats", caps_list(loc, caps))),
                None => lines.push(loc.text("details-not-probed")),
            }
        }
        DeviceKind::Bluetooth(f) => {
            if !f.address.is_empty() {
                lines.push(loc.format1("details-bt-address", "address", f.address.clone()));
            }
            lines.push(loc.text(match f.handsfree {
                HandsFreeState::Enabled => "details-bt-handsfree-on",
                HandsFreeState::Disabled => "details-bt-handsfree-off",
                HandsFreeState::Unknown => "details-bt-handsfree-unknown",
            }));
            match &f.codec {
                Some(codec) => lines.push(loc.format1("details-bt-codec", "codec", codec.clone())),
                None => lines.push(loc.text("details-bt-codec-unknown")),
            }
            if !f.mic_users.is_empty() {
                lines.push(loc.format1("details-bt-mic-users", "apps", loc.list(&f.mic_users)));
            }
        }
    }
    lines.join("\n")
}

/// Format name to choose in "Spatial sound" after installing an app.
pub fn spatial_format(p: ProposalKind) -> &'static str {
    match p {
        ProposalKind::InstallDolbyAccess => "Dolby Atmos for home theater",
        ProposalKind::InstallDtsSoundUnbound => "DTS:X for home theater",
        ProposalKind::BlockHandsFree => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearsmith_core::model::{BluetoothFacts, HdmiFacts};

    fn finding(kind: FindingKind) -> Finding {
        Finding {
            device_id: "x".into(),
            device_name: "Sonos Ace".into(),
            kind,
            severity: Severity::Problem,
            proposal: None,
        }
    }

    #[test]
    fn short_names() {
        assert_eq!(short_name("LG TV (NVIDIA High Definition Audio)"), "LG TV");
        assert_eq!(short_name("DENON-AVR (Intel(R) Display Audio)"), "DENON-AVR");
        assert_eq!(short_name("Speakers"), "Speakers");
        assert_eq!(short_name("(weird)"), "(weird)");
    }

    #[test]
    fn handsfree_sentence_in_both_languages() {
        let f = finding(FindingKind::HandsFreeActive { apps: vec!["Discord".into()] });
        assert_eq!(
            sentence(&Localizer::for_language("fr"), &f),
            "Sonos Ace est passé en qualité téléphone parce que Discord utilise son micro."
        );
        assert_eq!(
            sentence(&Localizer::for_language("en"), &f),
            "Sonos Ace switched to phone quality because Discord is using its microphone."
        );
    }

    #[test]
    fn every_proposal_has_label_and_note() {
        for loc in [Localizer::for_language("en"), Localizer::for_language("fr")] {
            for p in
                [ProposalKind::InstallDolbyAccess, ProposalKind::InstallDtsSoundUnbound, ProposalKind::BlockHandsFree]
            {
                assert!(!proposal_label(&loc, p).starts_with("proposal-"));
                assert!(!proposal_note(&loc, p).starts_with("proposal-"));
            }
        }
    }

    #[test]
    fn hdmi_details() {
        let loc = Localizer::for_language("en");
        let device = Device {
            id: "x".into(),
            name: "LG TV".into(),
            kind: DeviceKind::HdmiOutput(HdmiFacts {
                announced: Some(AudioCaps { eac3: true, atmos: true, max_pcm_channels: 8, ..Default::default() }),
                ..Default::default()
            }),
        };
        let d = details(&loc, &device);
        assert!(d.contains("Dolby Digital Plus, Dolby Atmos"), "{d}");
        assert!(d.contains("8 channels"), "{d}");
        assert!(d.contains("couldn't be asked"), "{d}");
    }

    #[test]
    fn bt_details() {
        let loc = Localizer::for_language("fr");
        let device = Device {
            id: "x".into(),
            name: "Casque".into(),
            kind: DeviceKind::Bluetooth(BluetoothFacts {
                address: "aa:bb:cc:dd:ee:ff".into(),
                handsfree: HandsFreeState::Disabled,
                ..Default::default()
            }),
        };
        let d = details(&loc, &device);
        assert!(d.contains("désactivé"), "{d}");
        assert!(d.contains("aa:bb:cc:dd:ee:ff"), "{d}");
    }
}
