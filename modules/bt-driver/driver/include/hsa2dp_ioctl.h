/*
 * Hearsmith A2DP driver <-> service interface.
 * SPDX-License-Identifier: MIT OR Apache-2.0
 *
 * The driver exposes one control device, \\.\HearsmithA2dp, reserved to
 * SYSTEM and Administrators. Every request names the headset by its
 * Bluetooth address. The Rust mirror lives in
 * modules/bt-driver/service/src/windows/ioctl.rs: keep both in sync and
 * bump HSA2DP_INTERFACE_VERSION on any change.
 *
 * The driver carries bytes only: AVDTP signalling and encoded media
 * packets in, PCM out. All protocol and codec work happens in the service.
 */
#pragma once

#define HSA2DP_INTERFACE_VERSION 1

#define HSA2DP_DOS_NAME L"\\DosDevices\\HearsmithA2dp"
#define HSA2DP_NT_NAME L"\\Device\\HearsmithA2dp"

/* Arrival / removal notifications for the service (never opened). */
/* {5D3A1C2E-8E4B-4E0C-9F31-6A2B7C1D4E58} */
DEFINE_GUID(GUID_DEVINTERFACE_HEARSMITH_A2DP,
    0x5d3a1c2e, 0x8e4b, 0x4e0c, 0x9f, 0x31, 0x6a, 0x2b, 0x7c, 0x1d, 0x4e, 0x58);

#define HSA2DP_CTL(n) CTL_CODE(FILE_DEVICE_UNKNOWN, 0x900 + (n), METHOD_BUFFERED, FILE_READ_DATA | FILE_WRITE_DATA)

/* in: none                        out: HSA2DP_DEVICE_LIST */
#define IOCTL_HSA2DP_LIST_DEVICES HSA2DP_CTL(0)
/* in: HSA2DP_TARGET               out: HSA2DP_EVENT (pended until an event) */
#define IOCTL_HSA2DP_WAIT_EVENT HSA2DP_CTL(1)
/* in: HSA2DP_TARGET (Channel)     out: HSA2DP_CHANNEL_INFO (pended until open) */
#define IOCTL_HSA2DP_CONNECT HSA2DP_CTL(2)
/* in: HSA2DP_TARGET (Channel)     out: none */
#define IOCTL_HSA2DP_DISCONNECT HSA2DP_CTL(3)
/* in: HSA2DP_TARGET + payload     out: none (completes when sent) */
#define IOCTL_HSA2DP_SEND HSA2DP_CTL(4)
/* in: HSA2DP_TARGET               out: one signalling packet (pended) */
#define IOCTL_HSA2DP_RECEIVE HSA2DP_CTL(5)
/* in: HSA2DP_TARGET               out: PCM bytes, 48 kHz s16le stereo (pended);
                                   0 bytes = playback stopped */
#define IOCTL_HSA2DP_READ_PCM HSA2DP_CTL(6)
/* in: HSA2DP_STATUS               out: none (shown by the audio endpoint) */
#define IOCTL_HSA2DP_SET_STATUS HSA2DP_CTL(7)

#define HSA2DP_CHANNEL_SIGNALLING 0
#define HSA2DP_CHANNEL_MEDIA 1

#define HSA2DP_MAX_DEVICES 8
#define HSA2DP_MAX_SIGNAL_PACKET 1024
#define HSA2DP_MAX_MEDIA_PACKET 2048

#define HSA2DP_PSM_AVDTP 0x0019

#include <pshpack8.h>

typedef struct _HSA2DP_DEVICE_INFO {
    ULONGLONG Address;
    ULONG Flags; /* HSA2DP_FLAG_* */
    ULONG Reserved;
} HSA2DP_DEVICE_INFO;

#define HSA2DP_FLAG_SIGNALLING_OPEN 0x1
#define HSA2DP_FLAG_MEDIA_OPEN 0x2
#define HSA2DP_FLAG_PLAYING 0x4

typedef struct _HSA2DP_DEVICE_LIST {
    ULONG Version; /* HSA2DP_INTERFACE_VERSION */
    ULONG Count;
    HSA2DP_DEVICE_INFO Devices[HSA2DP_MAX_DEVICES];
} HSA2DP_DEVICE_LIST;

typedef struct _HSA2DP_TARGET {
    ULONGLONG Address;
    ULONG Channel; /* HSA2DP_CHANNEL_*; ignored where not relevant */
    ULONG Length;  /* SEND: payload bytes following this header */
} HSA2DP_TARGET;

typedef enum _HSA2DP_EVENT_TYPE {
    Hsa2dpEventSignallingConnected = 1, /* Value: outgoing MTU */
    Hsa2dpEventSignallingDisconnected = 2,
    Hsa2dpEventMediaConnected = 3,      /* Value: outgoing MTU */
    Hsa2dpEventMediaDisconnected = 4,
    Hsa2dpEventPlaybackStarted = 5,
    Hsa2dpEventPlaybackStopped = 6,
    Hsa2dpEventRemoved = 7,
} HSA2DP_EVENT_TYPE;

typedef struct _HSA2DP_EVENT {
    ULONG Type;  /* HSA2DP_EVENT_TYPE */
    ULONG Value;
} HSA2DP_EVENT;

typedef struct _HSA2DP_CHANNEL_INFO {
    ULONG InMtu;
    ULONG OutMtu;
} HSA2DP_CHANNEL_INFO;

typedef struct _HSA2DP_STATUS {
    ULONGLONG Address;
    ULONG LatencyMs; /* reported as the endpoint's hardware delay */
    ULONG Reserved;
} HSA2DP_STATUS;

#include <poppack.h>
