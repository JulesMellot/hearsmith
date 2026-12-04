//! EDID parsing against real EDIDs.
//!
//! Fixtures come from the edid-decode test data (v4l-utils, MIT licensed,
//! see `fixtures/LICENSE-edid-decode`).

use hearsmith_hdmi::edid::{AudioFormat, parse};
use hearsmith_hdmi::{caps_names, match_edid};

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/{name}.bin", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

#[test]
fn lg_c9_has_atmos_over_ddplus_and_truehd() {
    let e = parse(&fixture("lg-oled-c9-hdmi")).unwrap();
    assert_eq!(e.manufacturer, "GSM");
    assert_eq!(e.monitor_name.as_deref(), Some("LG TV"));
    let eac3 = e.audio.iter().find(|s| s.format == AudioFormat::Eac3).unwrap();
    assert!(eac3.eac3_joc());
    assert_eq!(eac3.max_channels, 8);
    let caps = e.caps();
    assert!(caps.ac3 && caps.eac3 && caps.truehd && caps.atmos);
    assert!(caps.dts && caps.dts_hd);
    assert!(!caps.dtsx, "LG C9 does not flag DTS:X");
    assert_eq!(caps.max_pcm_channels, 2);
}

#[test]
fn denon_receiver_announces_dtsx_and_atmos() {
    let e = parse(&fixture("lg-oled55b6v-hdmi-denon-avr-x2300w-hdmi")).unwrap();
    assert_eq!(e.monitor_name.as_deref(), Some("DENON-AVR"));
    let caps = e.caps();
    assert!(caps.atmos);
    assert!(caps.dtsx);
    assert_eq!(caps.max_pcm_channels, 8);
    let names = e.format_names();
    assert!(names.contains(&"DTS:X".to_owned()));
    assert!(names.contains(&"Dolby Atmos".to_owned()));
}

#[test]
fn onkyo_receiver_announces_dtsx() {
    let e = parse(&fixture("vizio-m60c3-hdmi-onkyo-txnr555")).unwrap();
    assert_eq!(e.monitor_name.as_deref(), Some("TX-NR555"));
    let caps = e.caps();
    assert!(caps.dtsx && caps.atmos && caps.truehd);
}

#[test]
fn samsung_q800t_has_ddplus_without_joc() {
    let e = parse(&fixture("samsung-q800t-hdmi2.1")).unwrap();
    let caps = e.caps();
    assert!(caps.eac3 && caps.truehd);
    assert!(!caps.atmos, "no JOC / object audio bit in this EDID");
    assert!(!caps.dts);
}

#[test]
fn sony_x900f_has_dts_but_no_hd() {
    let e = parse(&fixture("sony-x900f-hdmi")).unwrap();
    let caps = e.caps();
    assert!(caps.dts && caps.eac3 && caps.ac3);
    assert!(!caps.dts_hd && !caps.atmos);
}

#[test]
fn plain_monitor_is_pcm_stereo() {
    let e = parse(&fixture("dell-p2415q-hdmi2.0")).unwrap();
    assert_eq!(e.monitor_name.as_deref(), Some("DELL P2415Q"));
    let caps = e.caps();
    assert!(!caps.has_any_bitstream());
    assert!(caps.max_pcm_channels <= 2);
}

#[test]
fn sample_rates_are_decoded() {
    let e = parse(&fixture("lg-oled-c9-hdmi")).unwrap();
    let pcm = e.audio.iter().find(|s| s.format == AudioFormat::Lpcm).unwrap();
    let rates = pcm.sample_rates_khz();
    assert!(rates.contains(&48.0) && rates.contains(&44.1));
}

#[test]
fn all_fixtures_have_valid_checksums() {
    for name in [
        "lg-oled-c9-hdmi",
        "lg-oled55b6v-hdmi-denon-avr-x2300w-hdmi",
        "samsung-q800t-hdmi2.1",
        "sony-x900f-hdmi",
        "vizio-m60c3-hdmi-onkyo-txnr555",
        "dell-p2415q-hdmi2.0",
    ] {
        assert_eq!(parse(&fixture(name)).unwrap().bad_checksums, 0, "{name}");
    }
}

#[test]
fn rejects_garbage() {
    assert!(parse(&[0u8; 10]).is_err());
    assert!(parse(&[0u8; 256]).is_err());
}

#[test]
fn truncated_cta_block_does_not_panic() {
    let mut data = fixture("lg-oled-c9-hdmi");
    // Claim an absurd data block length.
    data[128 + 4] = 0x3F;
    data[128 + 2] = 0xFF;
    let _ = parse(&data).unwrap();
}

#[test]
fn matching_by_display_name() {
    let edids = vec![
        parse(&fixture("dell-p2415q-hdmi2.0")).unwrap(),
        parse(&fixture("lg-oled-c9-hdmi")).unwrap(),
        parse(&fixture("lg-oled55b6v-hdmi-denon-avr-x2300w-hdmi")).unwrap(),
    ];
    let m = match_edid("LG TV (NVIDIA High Definition Audio)", &edids, false).unwrap();
    assert_eq!(m.monitor_name.as_deref(), Some("LG TV"));
    let m = match_edid("DENON-AVR (Intel(R) Display Audio)", &edids, false).unwrap();
    assert_eq!(m.monitor_name.as_deref(), Some("DENON-AVR"));
    assert!(match_edid("Speakers (Realtek)", &edids, false).is_none());
}

#[test]
fn single_output_fallback_uses_the_only_audio_edid() {
    let one = vec![parse(&fixture("lg-oled-c9-hdmi")).unwrap()];
    let m = match_edid("Digital Output (AMD HD Audio)", &one, true).unwrap();
    assert_eq!(m.monitor_name.as_deref(), Some("LG TV"));
    assert!(match_edid("Digital Output (AMD HD Audio)", &one, false).is_none());
    // Two displays with audio: ambiguous, no guess.
    let two = vec![parse(&fixture("dell-p2415q-hdmi2.0")).unwrap(), parse(&fixture("lg-oled-c9-hdmi")).unwrap()];
    assert!(match_edid("Digital Output (AMD HD Audio)", &two, true).is_none());
}

#[test]
fn caps_names_lists_formats() {
    let caps = parse(&fixture("lg-oled-c9-hdmi")).unwrap().caps();
    let names = caps_names(&caps);
    assert_eq!(names[0], "Dolby Digital");
    assert!(names.contains(&"Dolby Atmos".to_owned()));
}
