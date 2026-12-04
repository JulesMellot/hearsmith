# M3 — A2DP driver and codec service (optional, experimental)

Goal: high-quality Bluetooth codecs on Windows (SBC with good bitpools,
aptX, aptX HD, LDAC) for the devices the user picks, without touching any
other device.

> **Status:** design + service-side parsing only (`service/`: AVDTP
> signalling headers, capability lists, SBC and vendor codec ids, with
> tests). No kernel code yet. Comes last on the roadmap.

## Design

```
┌───────────────────────────── user mode ─────────────────────────────┐
│ Hearsmith codec service (Rust)                                       │
│   AVDTP signalling: DISCOVER → GET_ALL_CAPABILITIES →                │
│   SET_CONFIGURATION → OPEN → START                                   │
│   Encoders: SBC (libsbc, LGPL) · aptX / aptX HD (AOSP Apache-2.0 or   │
│   libopenaptx LGPL) · LDAC (AOSP libldac, Apache-2.0)                 │
│   Woken by events, MMCSS thread, adjustable latency                  │
└───────────────▲──────────────────────────────┬───────────────────────┘
                │ shared ring buffer (PCM in)  │ encoded media packets
┌───────────────┴──────────────────────────────▼───────────────────────┐
│ Minimal KMDF driver (C), only on the A2DP node of chosen devices      │
│   - opens the L2CAP channels (BRBs) for signalling and media          │
│   - exposes a Windows audio output (ACX or WaveRT)                    │
└──────────────────────────────────────────────────────────────────────┘
AVRCP (volume, buttons) stays with the Microsoft driver.
```

No AAC (patents) and no aptX Adaptive (no free encoder).

References: Microsoft samples `bluetooth/bthecho`, `audio/sysvad` and the
ACX samples; A2DP and AVDTP specifications (bluetooth.com); PipeWire /
BlueZ codec negotiation.

## Rules for kernel code

- Develop **only in a VM** (VMware or VirtualBox) with a USB Bluetooth
  dongle passed through, WinDbg kernel debugging over KDNET.
- **Driver Verifier** permanently enabled on our driver during tests.
- **No floating point in the kernel**: all encoding happens in the service.
- Annotate the IRQL of every function; check paged vs non-paged memory.
  SAL annotations; static analysis (Code Analysis and CodeQL) with zero
  warnings before every commit.
- Test signing (self-generated certificate) during development. Microsoft
  signing (EV + attestation) later, with a sponsor.
- **Never touch the A2DP node of a device the user did not tick.**

## Milestones

1. The driver takes the A2DP node in a VM and logs the codecs offered by
   the headset (test device: Sonos Ace). `service/` already decodes them.
2. SBC stream with a test tone.
3. Windows audio output.
4. aptX and aptX HD.
5. LDAC.
6. Latency setting.
