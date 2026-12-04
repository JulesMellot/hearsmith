<p align="center">
  <img src="assets/icon.svg" width="96" height="96" alt="Hearsmith logo">
</p>

<h1 align="center">Hearsmith</h1>

<p align="center">
  <b>Hearsmith – Fix Bluetooth & HDMI audio on Windows: aptX, aptX HD, LDAC, no more hands-free mode, Dolby Atmos & DTS:X setup. Free & open source.</b>
</p>

<p align="center">
  <a href="https://github.com/JulesMellot/hearsmith/actions/workflows/ci.yml"><img src="https://github.com/JulesMellot/hearsmith/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/JulesMellot/hearsmith/releases"><img src="https://img.shields.io/github/v/release/JulesMellot/hearsmith?include_prereleases&label=release" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue" alt="License">
</p>

---

Hearsmith is a small tray app that spots the classic Windows sound problems and fixes them in one click. It replaces the handful of single-purpose tools people install today, one per problem.

| You notice…                                                  | Hearsmith says…                                                                     | One click does…                                                           |
| ------------------------------------------------------------ | ----------------------------------------------------------------------------------- | ------------------------------------------------------------------------- |
| Your headphones suddenly sound like a phone call             | "Your headphones switched to phone quality because Discord is using their microphone." | Keeps music in high quality on that headset (blocks the hands-free mode). |
| Your TV or soundbar supports Dolby Atmos but you never get it | "Your LG TV supports Dolby Atmos. Install the free Dolby Access app to turn it on?"   | Installs Dolby Access from the Microsoft Store, then guides the last step. |
| Same for DTS:X                                               | "Your receiver supports DTS:X…"                                                      | Installs DTS Sound Unbound, then guides the last step.                    |
| The TV supports a format but Windows never sends it          | "…but Windows can't send it. Check the cable and the TV's audio setting."            | Explains what to check.                                                   |
| Bluetooth codecs (aptX, aptX HD, LDAC)                       | *Experimental:* "Use Hearsmith for this headset" (needs Windows test mode).            | Replaces the Windows driver for that headset's music only; undoable.      |

## Made for everyone

- **Zero setup.** Hearsmith looks at your devices on its own and shows what's fine and what isn't.
- **Plain words.** Technical bits (formats, codecs, EDID) are folded under *Details* for the curious.
- **One problem, one sentence, one button.** Never a settings form.
- **One notification at a time.** Say "No thanks" and Hearsmith won't ask again for that device.
- **Status at a glance.** The tray icon gets an orange dot when there's something to fix.
- **Everything can be undone.** Each device has a *Put it back as it was* button.
- **Your language.** French and English today, detected from Windows. More languages are welcome (see [Translating](docs/translating.md)).

## Principles

- **Light:** no polling. Hearsmith sleeps until Windows tells it something changed. Native Win32, no Electron, no web view.
- **Asks before acting:** it detects and suggests; nothing is installed or changed without your click.
- **Per device:** a fix only ever touches the device you chose.
- **Reversible:** every change is written to a journal with the original state, so it can be undone.
- **No proprietary redistribution:** Dolby and DTS apps come from the official Microsoft Store through `winget`, with your consent. Nothing is bundled.
- **Least privilege:** the app runs as a normal user. The few admin-only actions go through a tiny helper started on demand for that one action (you'll see the Windows permission prompt).

## Install

> **Status: alpha.** M1 (HDMI) and M2 (Bluetooth without a driver) are implemented but have only been compile- and unit-tested so far. Real-hardware feedback is very welcome: [open an issue](https://github.com/JulesMellot/hearsmith/issues).

- **Installer** (no admin rights): download `Hearsmith-Setup-<version>-x64.exe` from [Releases](https://github.com/JulesMellot/hearsmith/releases).
- **Portable:** download `Hearsmith-<version>-portable-x64.zip`, unzip anywhere, run `hearsmith.exe`.
- **winget** (once the package is accepted in the community repository): `winget install Hearsmith`

Requires Windows 10 1809 or later, x64.

### Updates

Hearsmith checks GitHub Releases at startup and then at most once a day (one timer, no polling). When a new version exists it shows a notification; nothing is downloaded until you click **Install the update**. Every download is verified against the release's `SHA256SUMS.txt` before it runs. You can turn automatic checks off from the tray menu. Details: [docs/updates.md](docs/updates.md).

## Privacy

Hearsmith has no telemetry and no account. Its only network traffic is the update check to `api.github.com` (and the download, if you accept an update). Store apps are installed by `winget` from the Microsoft Store when you ask for it.

## How it works

```
app/        Tray app + dialogs (standard user)
core/       Detection, diagnosis, rules engine, action journal, i18n, updater
helper/     Elevated helper, started on demand (admin-only actions)
modules/
  hdmi/       M1 - HDMI audio formats / Dolby / DTS
  bt-basic/   M2 - Bluetooth without a driver
  bt-driver/  M3 - A2DP driver + codec service (optional, experimental)
locales/    Translations (Fluent .ftl)
```

1. **Detection:** `IMMNotificationClient` (audio outputs), `DeviceWatcher` (Bluetooth), `CM_Register_Notification` (displays), audio session notifications (who opened the headset microphone).
2. **Diagnosis:** what the device can do (EDID / CTA-861 audio descriptors, Bluetooth services), what Windows actually uses (`IsFormatSupported` with IEC 61937 formats, active Hands-Free sessions), and the gap between the two.
3. **Proposal:** one clear notification.
4. **Action** on click, with progress, then guided steps for what can't be automated.
5. **Check** that the fix took, and remember the choice for that device.

More in [docs/architecture.md](docs/architecture.md) and the open questions in [docs/research.md](docs/research.md).

## Roadmap

- [x] **Foundation:** tray app, TOML settings, audio output and Bluetooth detection, action journal with undo, auto-update.
- [x] **M1 – HDMI:** EDID / SAD parsing, Windows format probe, Store app install with consent, guided steps.
- [x] **M2 – Bluetooth:** Bluetooth device list, per-device Hands-Free blocking, phone-quality detection.
- [ ] **v0.1 release:** real-hardware testing, screenshots, winget submission.
- [x] **M3 – experimental driver:** KMDF/ACX driver on the A2DP node of chosen headsets, AVDTP session, SBC / aptX / aptX HD / LDAC encoders, Windows audio output, per-headset opt-in with undo (test mode only).
- [ ] **M3 next:** real-headset testing, quality / latency settings in the UI, AVRCP volume, Microsoft-signed driver.

See [modules/bt-driver/README.md](modules/bt-driver/README.md) for the M3 plan.

## Build from source

```powershell
# Windows, Rust stable (MSVC toolchain)
cargo build --release -p hearsmith -p hearsmith-helper
cargo test --workspace
```

The platform-independent crates (rules engine, EDID parser, journal, i18n, updater logic, AVDTP parsing) also build and test on Linux and macOS.

## Contributing

Bug reports with your device model are gold. See [CONTRIBUTING.md](CONTRIBUTING.md) for conventions (Conventional Commits, every UI string in `locales/`, every system change through the journal).

## License

Licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.

*Windows is a trademark of Microsoft. Dolby, Dolby Atmos and Dolby Access are trademarks of Dolby Laboratories. DTS, DTS:X and DTS Sound Unbound are trademarks of DTS, Inc. aptX is a trademark of Qualcomm. LDAC is a trademark of Sony. Bluetooth is a trademark of the Bluetooth SIG. Hearsmith is not affiliated with any of them; these names are used only to describe what the tool works with.*
