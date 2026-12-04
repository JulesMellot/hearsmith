# Architecture

Hearsmith is a Cargo workspace. Everything that can be expressed without
touching Windows lives in plain, unit-tested Rust; Windows plumbing sits
behind `#[cfg(windows)]` in `platform/` or `windows.rs` files.

```
app/                 hearsmith.exe — tray icon, dialogs, wiring (standard user)
  src/text.rs          findings → sentences (portable, tested)
  src/icon.rs          the icon, drawn in code (portable, tested)
  src/win/             Win32 app: window, tray, TaskDialogs, executor, updater
core/                hearsmith-core
  src/model.rs         facts about devices
  src/rules.rs         rules engine: facts → findings + proposals
  src/notify.rs        "one notification at a time" policy
  src/actions.rs       action journal with undo
  src/config.rs        %APPDATA%\Hearsmith\config.toml
  src/i18n.rs          Fluent localizer, locale-aware numbers / dates / lists
  src/update.rs        update decision logic (semver, channels, SHA-256)
  src/platform/windows audio endpoints, Bluetooth watcher, device
                       notifications, WinHTTP, UI language
helper/              hearsmith-helper.exe — elevated, one whitelisted action
modules/hdmi/        M1 — EDID/CTA-861 parsing, IEC 61937 probe, Store apps
modules/bt-basic/    M2 — Hands-Free service, microphone sessions
modules/bt-driver/   M3 — experimental A2DP driver (optional)
  codecs/            SBC, aptX, aptX HD, LDAC encoders
  driver/            KMDF/ACX kernel driver (C++, WDK)
  service/           hearsmith-a2dp-service.exe: AVDTP + encoding
locales/<lang>/      Fluent translation files, embedded at build time
packaging/           Inno Setup script, winget manifest templates
```

## Event flow

```
Windows event ──► watcher callback (Windows thread)
                    └─► PostMessage(WM_APP_TOPOLOGY | WM_APP_SESSIONS)
UI thread ──► 400 ms debounce timer ──► refresh()
                gather facts (HDMI: EDID + format probe + installed apps;
                              Bluetooth: watcher list + HFP state + mic users)
                rules::evaluate(devices) → findings
                tray badge / tooltip
                Notifier::next() → at most one balloon
```

No loop ever wakes up on its own. The only timers are the refresh debounce
(armed by an event) and the daily update check (armed for the exact due
time).

| Source                              | API                                                   | Thread              |
| ----------------------------------- | ----------------------------------------------------- | ------------------- |
| Audio outputs added/removed/default | `IMMNotificationClient`                               | Windows audio thread |
| Bluetooth paired/connected          | `Windows.Devices.Enumeration.DeviceWatcher` (AQS)     | WinRT thread pool   |
| Displays (EDID changes)             | `CM_Register_Notification` (`GUID_DEVINTERFACE_MONITOR`) | cfgmgr thread     |
| Headset microphone opened/closed    | `IAudioSessionNotification` / `IAudioSessionEvents`   | dedicated MTA thread |

Session notifications are only delivered to MTA threads, so
`hearsmith_bt::windows::SessionWatcher` owns one, blocked on a channel
between rescans.

## User interface

Decided at milestone 1: **Win32 `TaskDialogIndirect`** rather than Slint.
See [adr/0001-ui-toolkit.md](adr/0001-ui-toolkit.md).

- Left click on the tray icon: overview (one command link per device).
- Device screen: sentences, the "fix" button, "No thanks", "Put it back as
  it was", a "Let Hearsmith watch this device" checkbox, folded *Details*.
- Progress: a task dialog with a marquee bar; the job runs on a worker.
- Right click: menu (open, check for updates, automatic checks, start with
  Windows, language, quit).

Dialogs run a nested message loop, so application state is only borrowed
for short, non-reentrant sections (`with_app`), never across a dialog.

## Actions and undo

Every change goes through `core::actions::Journal::perform`, which:

1. asks the executor whether the action is already in effect;
2. if not, runs it and records the inverse action;
3. records the entry (only on success) in `journal.toml`.

"Put it back as it was" replays the inverses for one device, newest first.
Actions that changed nothing (e.g. the app was already installed) record no
inverse, so undoing never removes something the user had before.

| Action                  | Runs as        | How                                         |
| ----------------------- | -------------- | ------------------------------------------- |
| Install / remove a Store app | user      | `winget … --source msstore`                 |
| Enable / disable a Bluetooth service | admin (helper) | `BluetoothSetServiceState`        |
| Turn Windows test mode on / off (M3) | admin (helper) | `bcdedit /set testsigning`        |
| Use the experimental driver on one headset (M3) | admin (helper) | `SetupCopyOEMInf` + `DiInstallDevice` on that headset's A2DP node only |

## Privileges

`hearsmith.exe` is `asInvoker`. `hearsmith-helper.exe` is
`requireAdministrator` and accepts one command per launch from a fixed
list (`set-service <mac> 111e on|off`, `a2dp-driver <mac> on|off`,
`test-signing on|off`); anything else exits with code 2.

The experimental driver package (`a2dp\` next to the helper) is checked
against SHA-256 hashes compiled into the release helper before anything is
installed, so a modified portable folder cannot get a different driver,
certificate or service installed with admin rights. The codec service runs
from `%ProgramFiles%\Hearsmith\A2DP`, never from the user's folder.

## Settings

`%APPDATA%\Hearsmith\config.toml`:

```toml
language = "fr"            # omitted = follow Windows

[updates]
automatic_check = true
last_check = 1796342400

[devices."bt:aa:bb:cc:dd:ee:ff"]
name = "Sonos Ace"
managed = true
declined = ["block-hands-free"]
```

A corrupted file is moved to `config.toml.bak` and defaults are used.
