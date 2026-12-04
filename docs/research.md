# Research notes and open questions

Things the spec flagged as "to verify" or "to investigate", with what we
know so far.

## Microsoft Store ids — verified

Checked against the endpoint the winget `msstore` source uses
(`https://storeedgefd.dsx.mp.microsoft.com/v9.0/packageManifests/<id>`):

| App               | Store id       | Package family name                          |
| ----------------- | -------------- | -------------------------------------------- |
| Dolby Access      | `9N0866FS04W8` | `DolbyLaboratories.DolbyAccess_rz1tebttyb220` |
| DTS Sound Unbound | `9PJ0NKL8MCSJ` | `DTSInc.DTSSoundUnbound_t5j2fzbtdg37r`        |

Re-check with `winget search --source msstore "Dolby Access"` if installs
start failing. Ids live in `modules/hdmi/src/lib.rs`.

## CTA-861 Short Audio Descriptors

Audio Format Codes: LPCM=1, AC-3=2, DTS=7, E-AC-3=10, DTS-HD=11,
MAT (TrueHD)=12, 15 = extended (real code in byte 3, bits 7..3).

| Bit (byte 3)   | Meaning                                         | Source                                         | Confidence |
| -------------- | ----------------------------------------------- | ---------------------------------------------- | ---------- |
| E-AC-3, bit 0  | Joint Object Coding → Dolby Atmos over DD+      | "Dolby Audio and Dolby Atmos over HDMI" v1.0   | high       |
| E-AC-3, bit 1  | JOC with ACMOD 28                               | same                                           | high       |
| MAT, bit 0     | TrueHD + object audio (Atmos over TrueHD)       | CTA-861-G/H                                    | high       |
| DTS-HD, bit 1  | **DTS:X**                                       | reverse-engineered (edid-decode, AVS Forum)    | **medium** |

**DTS:X is not documented in the public CTA-861 text.** We follow the
edid-decode interpretation, confirmed by the Denon AVR-X2300W and Onkyo
TX-NR555 EDIDs in our fixtures (both DTS:X receivers set the bit; the LG C9,
which doesn't decode DTS:X, doesn't). The rules therefore only *suggest*
DTS Sound Unbound, they never claim DTS:X will work. Help wanted: EDIDs from
more DTS:X-capable devices (`modules/hdmi/tests/fixtures`).

## Windows probe (`IsFormatSupported`)

Exclusive-mode probe with `WAVEFORMATEXTENSIBLE_IEC61937` and the
`KSDATAFORMAT_SUBTYPE_IEC61937_*` sub-formats: AC-3 and DTS at 48 kHz / 2 ch,
DD+ at 192 kHz / 2 ch, DTS-HD and MLP (TrueHD) at 192 kHz / 8 ch (HBR).
`S_OK` = accepted; `AUDCLNT_E_UNSUPPORTED_FORMAT` = refused; anything else
(device in use, asleep) = "could not ask", shown as such in *Details*.

The probe cannot see JOC/Atmos (it's inside the DD+ / TrueHD stream), so
Atmos itself comes from the EDID only.

## Turning spatial sound on programmatically — open

No documented API. The *Spatial sound* choice is stored per endpoint, but
writing it from outside the Settings app is undocumented and may need the
Audio Endpoint Builder to reload. **Status:** guided step only (button
opens `ms-settings:sound` with a one-line instruction). If a reliable method
is found it will ship as an *experimental* option, off by default.

## Current Bluetooth codec — open

No public API reports the active A2DP codec on Windows 10/11. The
Microsoft stack negotiates SBC (and AAC on recent builds), some vendor
Bluetooth drivers add their own codecs, and none of them exposes which one
is in use. **Status:** shown as
"not visible yet" in *Details* with the Windows driver. With the
experimental M3 driver, the service does the negotiation itself and writes
the codec to `%ProgramData%\Hearsmith\A2DP\status.json`, which the app
reads.

## Detecting the switch to phone quality

Windows falls back to the Hands-Free profile (mono, 16 kHz or worse) as
soon as an app records from the headset microphone. Detection:

1. find the capture endpoints whose bus enumerator is `BTHHFENUM`;
2. match them to the paired device through the shared **container id**
   (`PKEY_Device_ContainerId` ↔ `System.Devices.Aep.ContainerId`);
3. list active audio sessions on those endpoints
   (`IAudioSessionManager2` → `IAudioSessionControl2::GetProcessId`).

`IAudioSessionNotification` is only delivered on MTA threads and only after
`GetSessionEnumerator` has been called once; both are handled.

## Blocking Hands-Free

`BluetoothSetServiceState(radio, device, {0000111E-…}, BLUETOOTH_SERVICE_DISABLE)`
is the programmatic equivalent of unticking *Handsfree Telephony* in the
classic Control Panel. It needs administrator rights, hence the helper.
Some headsets also expose the older Headset profile (HSP, 0x1108); if
real-world tests show Windows falling back to HSP, the helper whitelist will
be extended to it.
