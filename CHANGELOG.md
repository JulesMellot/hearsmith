# Changelog

All notable changes to Hearsmith. Format based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), versions follow
[Semantic Versioning](https://semver.org/).

## [0.1.0-alpha.2] – 2026-12-04

### Added

- **M3 – experimental A2DP driver**, per headset and opt-in: KMDF/ACX
  driver on the A2DP node of the chosen headset only, Windows codec
  service (AVDTP session, SBC / aptX / aptX HD / LDAC encoders), Windows
  audio output. Needs Windows test mode; refused when Secure Boot is on.
- "Use Hearsmith for this headset" / "Stop using" in *Details*, journaled
  and undoable; the active codec is shown in *Details*.
- Helper commands `a2dp-driver` and `test-signing`; the driver package is
  checked against SHA-256 hashes built into the release helper.
- Release builds test-sign the driver with a throw-away certificate; the
  installer and portable zip carry it in `a2dp\`. Portable updates now
  bring those files along.
- CI builds the driver with the WDK and runs Code Analysis.

## [0.1.0-alpha.1] – 2026-12-04

First public preview. Compile- and unit-tested; not yet tested on a wide
range of real hardware.

### Added

- Tray app with a normal icon and a badge when something can be fixed;
  native dialogs (one sentence, one button, folded *Details*).
- Event-driven detection: audio outputs, paired Bluetooth devices,
  displays, headset microphone sessions. No polling.
- **M1 – HDMI:** EDID / CTA-861 Short Audio Descriptor parsing (Dolby
  Digital, DD+, Atmos via JOC or MAT, TrueHD, DTS, DTS-HD, DTS:X hint),
  cross-checked with Windows (`IsFormatSupported`, IEC 61937); proposes
  Dolby Access / DTS Sound Unbound from the Microsoft Store via winget, then
  guides the last steps.
- **M2 – Bluetooth:** detects when an app (Discord, Teams…) drops a headset
  to phone quality, and can block the Hands-Free profile for that headset
  only, through an on-demand elevated helper.
- Action journal with per-device "Put it back as it was".
- Settings in `%APPDATA%\Hearsmith\config.toml`; refusals remembered per
  device.
- French and English, detected from Windows; Fluent files; locale-aware
  numbers, units, dates and lists.
- Automatic updates from GitHub Releases with SHA-256 verification,
  installer and portable modes, opt-out from the tray menu.
- Per-user installer (no admin), portable zip, winget manifests.
- **M3 groundwork:** AVDTP signalling and codec capability parsing (SBC,
  aptX, aptX HD, LDAC) for the future driver.

[0.1.0-alpha.2]: https://github.com/JulesMellot/hearsmith/releases/tag/v0.1.0-alpha.2
[0.1.0-alpha.1]: https://github.com/JulesMellot/hearsmith/releases/tag/v0.1.0-alpha.1
