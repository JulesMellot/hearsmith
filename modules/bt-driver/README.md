# M3 — A2DP driver and codec service (optional, experimental)

Goal: high-quality Bluetooth codecs on Windows (SBC with good bitpools,
aptX, aptX HD, LDAC) for the headsets the user picks, without touching any
other device.

> **Status: experimental, test-signed.** Everything is written, builds in
> CI and is unit-tested (AVDTP session, codec choice, encoders), but it has
> not been run on many real headsets yet. It needs Windows **test mode**,
> which Windows refuses while **Secure Boot** is on. Please report results
> in Issues: headset model, Windows build, what you heard, and
> `%ProgramData%\Hearsmith\A2DP\service.log`.

## How it fits together

```
┌──────────────────────────── user mode ──────────────────────────────┐
│ hearsmith.exe (standard user)                                        │
│   "Use Hearsmith for this headset" ─► hearsmith-helper.exe (admin,   │
│   one command) ─► installs driver + service, per headset             │
│   reads %ProgramData%\Hearsmith\A2DP\status.json (codec, state)      │
│                                                                      │
│ hearsmith-a2dp-service.exe (Windows service, LocalSystem)            │
│   AVDTP: DISCOVER → GET_(ALL_)CAPABILITIES → SET_CONFIGURATION →     │
│   OPEN → START, and the headset-initiated variants                   │
│   Encoders: SBC · aptX · aptX HD · LDAC (codecs/)                    │
│   One worker per headset; PCM thread at MMCSS "Pro Audio"            │
│   Woken by driver events and device / ACL notifications, no polling  │
└───────────────▲───────────────────────────────┬──────────────────────┘
                │ \\.\HearsmithA2dp (IOCTLs,      │ encoded media packets
                │ SYSTEM + Administrators only)  │ PCM in, events out
┌───────────────┴───────────────────────────────▼──────────────────────┐
│ hearsmith_a2dp.sys — KMDF + ACX, only on the A2DP node of chosen     │
│ headsets                                                              │
│   L2CAP (BRBs): PSM 0x19 server + client, signalling and media       │
│   ACX render circuit: a normal Windows audio output, 48 kHz / 16-bit │
│   PCM goes to the service; no floating point, no encoding in kernel  │
└──────────────────────────────────────────────────────────────────────┘
AVRCP (buttons) and Hands-Free stay with the Microsoft drivers.
```

- `codecs/` — encoders: SBC (written from the A2DP specification),
  aptX / aptX HD (port of FFmpeg's encoder, LGPL-2.1), LDAC (AOSP
  libldac, Apache-2.0, built from source).
  No AAC (patents), no aptX Adaptive (no free encoder).
- `driver/` — C++ KMDF/ACX driver, WDK NuGet packages, `/W4 /WX`, Code
  Analysis on. Built by `packaging/driver/build.ps1`.
- `service/` — Rust crate `hearsmith-a2dp`: sans-IO AVDTP session and
  worker (tested with a fake link) + the Windows service around it.

## Settings (per headset)

`%ProgramData%\Hearsmith\A2DP\settings.json`, read when a headset
connects. Not in the UI yet:

```json
{ "devices": { "AA:BB:CC:DD:EE:FF": { "quality": "balanced", "codec": "ldac" } } }
```

`quality`: `best` | `balanced` (default) | `stable`. `codec` (optional):
`sbc` | `aptx` | `aptx-hd` | `ldac`; falls back to the automatic order
(LDAC → aptX HD → aptX → SBC) when the headset doesn't offer it.

## Trying it

Best done in a VM (Hyper-V, VMware or VirtualBox) with a USB Bluetooth
dongle passed through, Secure Boot off in the VM.

1. Install a release that contains `a2dp\` next to `hearsmith.exe`
   (official releases only: local builds have no package hashes and the
   helper refuses them).
2. Open the headset in Hearsmith → **Use Hearsmith for this headset
   (experimental)**. The first time, Hearsmith turns on test mode and asks
   you to restart; click the button again afterwards.
3. Play music. *Details* shows the codec; the service log is in
   `%ProgramData%\Hearsmith\A2DP\service.log`.
4. **Stop using Hearsmith for this headset** (or *Put it back as it was*)
   reinstalls the Windows driver. After the last headset, the service,
   driver package and test certificate are removed too.

> Before uninstalling Hearsmith, click *Stop using Hearsmith* on each
> headset. Uninstalling the app leaves the driver in place (it keeps
> working), and test mode stays on until you turn it off with
> `bcdedit /set testsigning off` (admin) and restart.

Driver development rules:

- Develop **only in a VM**, WinDbg kernel debugging over KDNET.
- **Driver Verifier** on `hearsmith_a2dp.sys` during tests.
- **No floating point in the kernel** (the build script checks).
- IRQL / SAL annotations on every function; paged code marked; Code
  Analysis with zero warnings.
- Test signing with a throw-away certificate per release (its private key
  is deleted right after signing). Microsoft signing (EV + attestation)
  later, with a sponsor.
- **Never touch the A2DP node of a device the user did not tick.**

## Next

1. Real-headset testing (first device: Sonos Ace).
2. Quality / codec choice in *Details*; latency setting.
3. AVRCP absolute volume.
4. Remove the audio endpoint while the headset is disconnected.
5. Microsoft-signed driver, so test mode is no longer needed.
