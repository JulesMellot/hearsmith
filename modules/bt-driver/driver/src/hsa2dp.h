/*
 * Hearsmith A2DP driver (M3, experimental).
 * SPDX-License-Identifier: MIT OR Apache-2.0
 *
 * A minimal KMDF + ACX function driver for the A2DP node of the headsets the
 * user picked. It only moves bytes:
 *   - opens / accepts the two AVDTP L2CAP channels (signalling, media),
 *   - exposes a 48 kHz 16-bit stereo Windows audio output (ACX render),
 *   - hands PCM to the user-mode service and sends the media packets the
 *     service encodes.
 * No floating point, no codec, no protocol logic in kernel mode.
 *
 * Structure follows the Microsoft samples bluetooth/bthecho and
 * audio/Acx/Samples (MIT licensed).
 */
#pragma once

#include <ntddk.h>
#include <wdf.h>
#include <initguid.h>
#include <ntstrsafe.h>
#include <ntintsafe.h>
#include <bthdef.h>
#include <bthguid.h>
#include <bthioctl.h>
#include <bthddi.h>
#include <wdmsec.h>
#include <windef.h>
#include <ks.h>
#include <mmsystem.h>
#include <ksmedia.h>
#include <acx.h>

#include "hsa2dp_ioctl.h"

/* Pageable / discardable code (C++ cannot use #pragma alloc_text). */
#define HSA2DP_PAGED __declspec(code_seg("PAGE"))
#define HSA2DP_INIT __declspec(code_seg("INIT"))

#define HSA2DP_POOL_TAG 'dAsH'

#define HSA2DP_SAMPLE_RATE 48000
#define HSA2DP_CHANNELS 2
#define HSA2DP_BYTES_PER_FRAME 4
#define HSA2DP_BYTES_PER_SECOND (HSA2DP_SAMPLE_RATE * HSA2DP_BYTES_PER_FRAME)

/* PCM waiting for the service: 500 ms. */
#define HSA2DP_RING_SIZE (HSA2DP_BYTES_PER_SECOND / 2)
/* A PCM read completes once this much is buffered (10 ms). */
#define HSA2DP_PCM_THRESHOLD (HSA2DP_BYTES_PER_SECOND / 100)

#define HSA2DP_EVENT_QUEUE 32
#define HSA2DP_SIGNAL_QUEUE 8
#define HSA2DP_MAX_RT_PACKETS 4

#define HNS_PER_SEC 10000000ULL

typedef enum _HSA2DP_CHANNEL_STATE {
    ChannelClosed = 0,
    ChannelConnecting,
    ChannelConnected,
    ChannelClosing,
} HSA2DP_CHANNEL_STATE;

typedef struct _HSA2DP_DEVICE *PHSA2DP_DEVICE;

typedef struct _HSA2DP_CHANNEL {
    PHSA2DP_DEVICE Owner;
    ULONG Index; /* HSA2DP_CHANNEL_* */
    HSA2DP_CHANNEL_STATE State;
    L2CAP_CHANNEL_HANDLE Handle;
    USHORT InMtu;
    USHORT OutMtu;

    /* Open, open-response and close, one at a time; Idle is set while
       none is in flight. */
    WDFREQUEST BrbRequest;
    WDFMEMORY BrbMemory;
    union {
        struct _BRB_L2CA_OPEN_CHANNEL Open;
        struct _BRB_L2CA_CLOSE_CHANNEL Close;
    } Brb;
    KEVENT Idle;
    /* Disconnect asked while the open was in flight. */
    BOOLEAN CloseRequested;

    /* Pending IOCTL_HSA2DP_CONNECT requests (manual queue, control device). */
    WDFQUEUE ConnectQueue;

    /* Continuous reader, signalling channel only. */
    WDFREQUEST ReadRequest;
    WDFMEMORY ReadMemory;
    struct _BRB_L2CA_ACL_TRANSFER ReadBrb;
    BOOLEAN ReaderBusy;
    KEVENT ReaderIdle;
    UCHAR ReadBuffer[HSA2DP_MAX_SIGNAL_PACKET];
} HSA2DP_CHANNEL, *PHSA2DP_CHANNEL;

typedef struct _HSA2DP_DEVICE {
    WDFDEVICE Device;
    WDFIOTARGET IoTarget;
    BTH_PROFILE_DRIVER_INTERFACE Profile;
    BOOLEAN ProfileValid;
    BTH_ADDR Address;
    PVOID ServerHandle;

    /* Protects everything below plus the channel states. */
    WDFSPINLOCK Lock;
    HSA2DP_CHANNEL Channels[2];

    /* Manual queues on the control device. */
    WDFQUEUE EventQueue;
    WDFQUEUE ReceiveQueue;
    WDFQUEUE PcmQueue;

    HSA2DP_EVENT Events[HSA2DP_EVENT_QUEUE];
    ULONG EventHead;
    ULONG EventCount;

    UCHAR Signals[HSA2DP_SIGNAL_QUEUE][HSA2DP_MAX_SIGNAL_PACKET];
    ULONG SignalLength[HSA2DP_SIGNAL_QUEUE];
    ULONG SignalHead;
    ULONG SignalCount;

    PUCHAR Ring;
    ULONG RingRead;
    ULONG RingFill;
    BOOLEAN Playing;
    ULONG LatencyMs;

    ACXCIRCUIT Render;
    BOOLEAN Removed;
} HSA2DP_DEVICE;

WDF_DECLARE_CONTEXT_TYPE_WITH_NAME(HSA2DP_DEVICE, GetDeviceContext)

/* One-shot BRB: sends (Original = the IOCTL to complete) and rejected
   incoming connections. */
typedef struct _HSA2DP_SEND_CONTEXT {
    PHSA2DP_DEVICE Owner;
    WDFREQUEST Original;
    ULONG Length;
    union {
        struct _BRB_L2CA_ACL_TRANSFER Acl;
        struct _BRB_L2CA_OPEN_CHANNEL Open;
    } Brb;
} HSA2DP_SEND_CONTEXT, *PHSA2DP_SEND_CONTEXT;

WDF_DECLARE_CONTEXT_TYPE_WITH_NAME(HSA2DP_SEND_CONTEXT, GetSendContext)

typedef struct _HSA2DP_STREAM {
    PHSA2DP_DEVICE Owner;
    ACXSTREAM Stream;
    ACX_STREAM_STATE State;
    ULONG PacketCount;
    ULONG PacketSize;
    ULONG FirstPacketOffset;
    PVOID Packets[HSA2DP_MAX_RT_PACKETS];
    WDFTIMER Timer;
    LONG64 CurrentPacket;
    ULONGLONG Position;
    ULONGLONG StartTime;
    ULONGLONG StartPosition;
    ULONGLONG GlitchAdjust;
    LARGE_INTEGER QpcFrequency;
} HSA2DP_STREAM, *PHSA2DP_STREAM;

WDF_DECLARE_CONTEXT_TYPE_WITH_NAME(HSA2DP_STREAM, GetStreamContext)

typedef struct _HSA2DP_TIMER_CONTEXT {
    PHSA2DP_STREAM Stream;
} HSA2DP_TIMER_CONTEXT;

WDF_DECLARE_CONTEXT_TYPE_WITH_NAME(HSA2DP_TIMER_CONTEXT, GetTimerContext)

/*
 * Functions shared between files have C linkage: code_seg("PAGE") changes
 * the C++ decorated name, so a paged definition would not match a plain
 * C++ declaration at link time.
 */
extern "C" {

/* driver.cpp */
DRIVER_INITIALIZE DriverEntry;
EVT_WDF_DRIVER_DEVICE_ADD Hsa2dpEvtDeviceAdd;
EVT_WDF_DEVICE_PREPARE_HARDWARE Hsa2dpEvtPrepareHardware;
EVT_WDF_DEVICE_RELEASE_HARDWARE Hsa2dpEvtReleaseHardware;
EVT_WDF_OBJECT_CONTEXT_CLEANUP Hsa2dpEvtDeviceCleanup;

/* control.cpp */
_IRQL_requires_(PASSIVE_LEVEL)
NTSTATUS Hsa2dpControlAttach(_In_ WDFDRIVER Driver, _In_ PHSA2DP_DEVICE Dev);

_IRQL_requires_(PASSIVE_LEVEL)
VOID Hsa2dpControlDetach(_In_ PHSA2DP_DEVICE Dev);

_IRQL_requires_max_(DISPATCH_LEVEL)
VOID Hsa2dpPostEvent(_In_ PHSA2DP_DEVICE Dev, _In_ HSA2DP_EVENT_TYPE Type, _In_ ULONG Value);

_IRQL_requires_max_(DISPATCH_LEVEL)
VOID Hsa2dpDeliverSignal(_In_ PHSA2DP_DEVICE Dev, _In_reads_bytes_(Length) const UCHAR* Data, _In_ ULONG Length);

_IRQL_requires_max_(DISPATCH_LEVEL)
VOID Hsa2dpPcmWrite(_In_ PHSA2DP_DEVICE Dev, _In_reads_bytes_(Length) const UCHAR* Data, _In_ ULONG Length);

_IRQL_requires_max_(DISPATCH_LEVEL)
VOID Hsa2dpPcmFlushReaders(_In_ PHSA2DP_DEVICE Dev);

/* bth.cpp */
_IRQL_requires_(PASSIVE_LEVEL)
NTSTATUS Hsa2dpBthStart(_In_ PHSA2DP_DEVICE Dev);

_IRQL_requires_(PASSIVE_LEVEL)
VOID Hsa2dpBthStop(_In_ PHSA2DP_DEVICE Dev);

_IRQL_requires_max_(DISPATCH_LEVEL)
NTSTATUS Hsa2dpBthConnect(_In_ PHSA2DP_DEVICE Dev, _In_ ULONG Channel);

_IRQL_requires_max_(DISPATCH_LEVEL)
VOID Hsa2dpBthDisconnect(_In_ PHSA2DP_DEVICE Dev, _In_ ULONG Channel);

_IRQL_requires_max_(DISPATCH_LEVEL)
NTSTATUS Hsa2dpBthSend(
    _In_ PHSA2DP_DEVICE Dev,
    _In_ ULONG Channel,
    _In_ WDFREQUEST Original,
    _In_reads_bytes_(Length) const UCHAR* Data,
    _In_ ULONG Length);

/* audio.cpp */
_IRQL_requires_(PASSIVE_LEVEL)
NTSTATUS Hsa2dpAudioCreateCircuit(_In_ PHSA2DP_DEVICE Dev);

} /* extern "C" */
