/*
 * Control device (\\.\HearsmithA2dp) and the request queues the service
 * waits on. Only SYSTEM and Administrators can open it.
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
#include "hsa2dp.h"

DECLARE_CONST_UNICODE_STRING(g_NtName, HSA2DP_NT_NAME);
DECLARE_CONST_UNICODE_STRING(g_DosName, HSA2DP_DOS_NAME);

/* Devices currently attached; guarded by g_ListLock (spin lock: lookups
   happen at DISPATCH_LEVEL). Control device creation / deletion is
   serialised by g_ControlLock at PASSIVE_LEVEL. */
static KSPIN_LOCK g_ListLock;
/* A synchronisation event used as a lock: unlike a fast mutex it keeps the
   caller at PASSIVE_LEVEL, which WdfDeviceCreate and queue purges need. */
static KEVENT g_ControlLock;
static LONG g_Initialised = 0;
static WDFDEVICE g_Control = NULL;
static PHSA2DP_DEVICE g_Devices[HSA2DP_MAX_DEVICES];

static EVT_WDF_IO_QUEUE_IO_DEVICE_CONTROL Hsa2dpEvtControlIoctl;

_IRQL_requires_(PASSIVE_LEVEL)
static VOID Hsa2dpGlobalsInit(VOID)
{
    if (InterlockedCompareExchange(&g_Initialised, 1, 0) == 0) {
        KeInitializeSpinLock(&g_ListLock);
        KeInitializeEvent(&g_ControlLock, SynchronizationEvent, TRUE);
        InterlockedExchange(&g_Initialised, 2);
    }
    while (InterlockedCompareExchange(&g_Initialised, 2, 2) != 2) {
        YieldProcessor();
    }
}

_IRQL_requires_(PASSIVE_LEVEL)
static VOID Hsa2dpControlLock(VOID)
{
    KeEnterCriticalRegion();
    (VOID)KeWaitForSingleObject(&g_ControlLock, Executive, KernelMode, FALSE, NULL);
}

_IRQL_requires_(PASSIVE_LEVEL)
static VOID Hsa2dpControlUnlock(VOID)
{
    KeSetEvent(&g_ControlLock, IO_NO_INCREMENT, FALSE);
    KeLeaveCriticalRegion();
}

_IRQL_requires_(PASSIVE_LEVEL)
static NTSTATUS Hsa2dpCreateControlDevice(_In_ WDFDRIVER Driver)
{
    PWDFDEVICE_INIT init;
    WDF_IO_QUEUE_CONFIG queueConfig;
    WDF_OBJECT_ATTRIBUTES attributes;
    WDFDEVICE control;
    WDFQUEUE queue;
    NTSTATUS status;

    init = WdfControlDeviceInitAllocate(Driver, &SDDL_DEVOBJ_SYS_ALL_ADM_ALL);
    if (init == NULL) {
        return STATUS_INSUFFICIENT_RESOURCES;
    }
    WdfDeviceInitSetExclusive(init, FALSE);
    WdfDeviceInitSetDeviceType(init, FILE_DEVICE_UNKNOWN);
    WdfDeviceInitSetCharacteristics(init, FILE_DEVICE_SECURE_OPEN, FALSE);
    status = WdfDeviceInitAssignName(init, &g_NtName);
    if (!NT_SUCCESS(status)) {
        WdfDeviceInitFree(init);
        return status;
    }

    WDF_OBJECT_ATTRIBUTES_INIT(&attributes);
    status = WdfDeviceCreate(&init, &attributes, &control);
    if (!NT_SUCCESS(status)) {
        WdfDeviceInitFree(init);
        return status;
    }

    status = WdfDeviceCreateSymbolicLink(control, &g_DosName);
    if (!NT_SUCCESS(status)) {
        WdfObjectDelete(control);
        return status;
    }

    WDF_IO_QUEUE_CONFIG_INIT_DEFAULT_QUEUE(&queueConfig, WdfIoQueueDispatchParallel);
    queueConfig.PowerManaged = WdfFalse;
    queueConfig.EvtIoDeviceControl = Hsa2dpEvtControlIoctl;
    status = WdfIoQueueCreate(control, &queueConfig, WDF_NO_OBJECT_ATTRIBUTES, &queue);
    if (!NT_SUCCESS(status)) {
        WdfObjectDelete(control);
        return status;
    }

    WdfControlFinishInitializing(control);
    g_Control = control;
    return STATUS_SUCCESS;
}

_IRQL_requires_(PASSIVE_LEVEL)
static NTSTATUS Hsa2dpCreateManualQueue(_Out_ WDFQUEUE* Queue)
{
    WDF_IO_QUEUE_CONFIG config;
    WDF_IO_QUEUE_CONFIG_INIT(&config, WdfIoQueueDispatchManual);
    config.PowerManaged = WdfFalse;
    return WdfIoQueueCreate(g_Control, &config, WDF_NO_OBJECT_ATTRIBUTES, Queue);
}

/* Not paged: takes spin locks. */
_Use_decl_annotations_
NTSTATUS Hsa2dpControlAttach(WDFDRIVER Driver, PHSA2DP_DEVICE Dev)
{
    NTSTATUS status = STATUS_SUCCESS;
    KIRQL irql;
    ULONG slot = HSA2DP_MAX_DEVICES;

        Hsa2dpGlobalsInit();

    Hsa2dpControlLock();
    if (g_Control == NULL) {
        status = Hsa2dpCreateControlDevice(Driver);
    }
    if (NT_SUCCESS(status)) {
        status = Hsa2dpCreateManualQueue(&Dev->EventQueue);
    }
    if (NT_SUCCESS(status)) {
        status = Hsa2dpCreateManualQueue(&Dev->ReceiveQueue);
    }
    if (NT_SUCCESS(status)) {
        status = Hsa2dpCreateManualQueue(&Dev->PcmQueue);
    }
    for (ULONG i = 0; i < 2 && NT_SUCCESS(status); i++) {
        status = Hsa2dpCreateManualQueue(&Dev->Channels[i].ConnectQueue);
    }
    if (NT_SUCCESS(status)) {
        KeAcquireSpinLock(&g_ListLock, &irql);
        for (ULONG i = 0; i < HSA2DP_MAX_DEVICES; i++) {
            if (g_Devices[i] == NULL) {
                g_Devices[i] = Dev;
                slot = i;
                break;
            }
        }
        KeReleaseSpinLock(&g_ListLock, irql);
        if (slot == HSA2DP_MAX_DEVICES) {
            status = STATUS_TOO_MANY_NODES;
        }
    }
    Hsa2dpControlUnlock();
    /* On failure the device creation fails and cleanup detaches. */
    return status;
}

_IRQL_requires_(PASSIVE_LEVEL)
static VOID Hsa2dpDeleteQueue(_Inout_ WDFQUEUE* Queue)
{
    if (*Queue != NULL) {
        WdfIoQueuePurgeSynchronously(*Queue);
        WdfObjectDelete(*Queue);
        *Queue = NULL;
    }
}

/* Not paged: takes spin locks. */
_Use_decl_annotations_
VOID Hsa2dpControlDetach(PHSA2DP_DEVICE Dev)
{
    KIRQL irql;
    BOOLEAN empty = TRUE;

        if (InterlockedCompareExchange(&g_Initialised, 2, 2) != 2) {
        return;
    }

    Hsa2dpControlLock();
    KeAcquireSpinLock(&g_ListLock, &irql);
    for (ULONG i = 0; i < HSA2DP_MAX_DEVICES; i++) {
        if (g_Devices[i] == Dev) {
            g_Devices[i] = NULL;
        }
        if (g_Devices[i] != NULL) {
            empty = FALSE;
        }
    }
    KeReleaseSpinLock(&g_ListLock, irql);

    /* Wake anyone still waiting on this device. Handles are cleared under
       the lock first so producers and late IOCTLs stop using them. */
    WDFQUEUE queues[5];
    WdfSpinLockAcquire(Dev->Lock);
    queues[0] = Dev->EventQueue;
    queues[1] = Dev->ReceiveQueue;
    queues[2] = Dev->PcmQueue;
    queues[3] = Dev->Channels[0].ConnectQueue;
    queues[4] = Dev->Channels[1].ConnectQueue;
    Dev->EventQueue = NULL;
    Dev->ReceiveQueue = NULL;
    Dev->PcmQueue = NULL;
    Dev->Channels[0].ConnectQueue = NULL;
    Dev->Channels[1].ConnectQueue = NULL;
    WdfSpinLockRelease(Dev->Lock);
    for (ULONG i = 0; i < ARRAYSIZE(queues); i++) {
        Hsa2dpDeleteQueue(&queues[i]);
    }

    if (empty && g_Control != NULL) {
        WdfObjectDelete(g_Control);
        g_Control = NULL;
    }
    Hsa2dpControlUnlock();
}

/* Parks a request in one of the device's manual queues; caller holds the
   device lock. */
_IRQL_requires_max_(DISPATCH_LEVEL)
static NTSTATUS Hsa2dpForwardLocked(_In_ WDFREQUEST Request, _In_opt_ WDFQUEUE Queue)
{
    if (Queue == NULL) {
        return STATUS_DELETE_PENDING;
    }
    return WdfRequestForwardToIoQueue(Request, Queue);
}

/* Finds the device for an address and takes a reference on it. */
_IRQL_requires_max_(DISPATCH_LEVEL)
static PHSA2DP_DEVICE Hsa2dpLookup(_In_ ULONGLONG Address)
{
    PHSA2DP_DEVICE found = NULL;
    KIRQL irql;

    KeAcquireSpinLock(&g_ListLock, &irql);
    for (ULONG i = 0; i < HSA2DP_MAX_DEVICES; i++) {
        PHSA2DP_DEVICE dev = g_Devices[i];
        if (dev != NULL && dev->Address == Address && !dev->Removed) {
            WdfObjectReference(dev->Device);
            found = dev;
            break;
        }
    }
    KeReleaseSpinLock(&g_ListLock, irql);
    return found;
}

_IRQL_requires_max_(DISPATCH_LEVEL)
static VOID Hsa2dpCompleteWith(_In_ WDFREQUEST Request, _In_reads_bytes_(Length) const VOID* Data, _In_ size_t Length)
{
    PVOID buffer;
    size_t size;
    NTSTATUS status = STATUS_SUCCESS;

    if (Length > 0) {
        status = WdfRequestRetrieveOutputBuffer(Request, Length, &buffer, &size);
        if (NT_SUCCESS(status) && size < Length) {
            status = STATUS_BUFFER_TOO_SMALL;
        }
        if (NT_SUCCESS(status)) {
            RtlCopyMemory(buffer, Data, Length);
        }
    }
    WdfRequestCompleteWithInformation(Request, status, NT_SUCCESS(status) ? Length : 0);
}

_Use_decl_annotations_
VOID Hsa2dpPostEvent(PHSA2DP_DEVICE Dev, HSA2DP_EVENT_TYPE Type, ULONG Value)
{
    HSA2DP_EVENT event = { (ULONG)Type, Value };
    WDFREQUEST waiting = NULL;

    WdfSpinLockAcquire(Dev->Lock);
    if (Dev->EventQueue == NULL || !NT_SUCCESS(WdfIoQueueRetrieveNextRequest(Dev->EventQueue, &waiting))) {
        waiting = NULL;
        if (Dev->EventCount < HSA2DP_EVENT_QUEUE) {
            Dev->Events[(Dev->EventHead + Dev->EventCount) % HSA2DP_EVENT_QUEUE] = event;
            Dev->EventCount++;
        }
        /* Full: the oldest events are the least useful; drop the new one. */
    }
    WdfSpinLockRelease(Dev->Lock);

    if (waiting != NULL) {
        Hsa2dpCompleteWith(waiting, &event, sizeof(event));
    }
}

_Use_decl_annotations_
VOID Hsa2dpDeliverSignal(PHSA2DP_DEVICE Dev, const UCHAR* Data, ULONG Length)
{
    WDFREQUEST waiting = NULL;

    if (Length == 0 || Length > HSA2DP_MAX_SIGNAL_PACKET) {
        return;
    }
    WdfSpinLockAcquire(Dev->Lock);
    if (Dev->ReceiveQueue == NULL || !NT_SUCCESS(WdfIoQueueRetrieveNextRequest(Dev->ReceiveQueue, &waiting))) {
        waiting = NULL;
        if (Dev->SignalCount < HSA2DP_SIGNAL_QUEUE) {
            ULONG slot = (Dev->SignalHead + Dev->SignalCount) % HSA2DP_SIGNAL_QUEUE;
            RtlCopyMemory(Dev->Signals[slot], Data, Length);
            Dev->SignalLength[slot] = Length;
            Dev->SignalCount++;
        }
    }
    WdfSpinLockRelease(Dev->Lock);

    if (waiting != NULL) {
        Hsa2dpCompleteWith(waiting, Data, Length);
    }
}

/* Copies up to Capacity bytes of buffered PCM; caller holds the lock. */
_IRQL_requires_max_(DISPATCH_LEVEL)
static ULONG Hsa2dpRingTake(_In_ PHSA2DP_DEVICE Dev, _Out_writes_bytes_(Capacity) PUCHAR Out, _In_ ULONG Capacity)
{
    ULONG take = min(Capacity, Dev->RingFill);
    ULONG first = min(take, HSA2DP_RING_SIZE - Dev->RingRead);

    RtlCopyMemory(Out, Dev->Ring + Dev->RingRead, first);
    RtlCopyMemory(Out + first, Dev->Ring, take - first);
    Dev->RingRead = (Dev->RingRead + take) % HSA2DP_RING_SIZE;
    Dev->RingFill -= take;
    return take;
}

/* Completes one waiting PCM read if enough data is there (or playback
   stopped). Caller holds the lock; returns the request to complete. */
_IRQL_requires_max_(DISPATCH_LEVEL)
static WDFREQUEST Hsa2dpPcmServeLocked(_In_ PHSA2DP_DEVICE Dev, _Out_ ULONG_PTR* Bytes)
{
    WDFREQUEST request;
    PVOID buffer;
    size_t size;

    *Bytes = 0;
    if (Dev->PcmQueue == NULL || (Dev->Playing && Dev->RingFill < HSA2DP_PCM_THRESHOLD)) {
        return NULL;
    }
    if (!NT_SUCCESS(WdfIoQueueRetrieveNextRequest(Dev->PcmQueue, &request))) {
        return NULL;
    }
    if (NT_SUCCESS(WdfRequestRetrieveOutputBuffer(request, HSA2DP_BYTES_PER_FRAME, &buffer, &size))) {
        ULONG capacity = (ULONG)min(size, (size_t)HSA2DP_RING_SIZE);
        capacity -= capacity % HSA2DP_BYTES_PER_FRAME;
        *Bytes = Hsa2dpRingTake(Dev, (PUCHAR)buffer, capacity);
    }
    return request;
}

_Use_decl_annotations_
VOID Hsa2dpPcmWrite(PHSA2DP_DEVICE Dev, const UCHAR* Data, ULONG Length)
{
    WDFREQUEST request;
    ULONG_PTR bytes = 0;

    WdfSpinLockAcquire(Dev->Lock);
    /* Service too slow: drop the oldest audio rather than grow latency. */
    if (Length > HSA2DP_RING_SIZE) {
        Data += Length - HSA2DP_RING_SIZE;
        Length = HSA2DP_RING_SIZE;
    }
    if (Dev->RingFill + Length > HSA2DP_RING_SIZE) {
        ULONG drop = Dev->RingFill + Length - HSA2DP_RING_SIZE;
        Dev->RingRead = (Dev->RingRead + drop) % HSA2DP_RING_SIZE;
        Dev->RingFill -= drop;
    }
    ULONG write = (Dev->RingRead + Dev->RingFill) % HSA2DP_RING_SIZE;
    ULONG first = min(Length, HSA2DP_RING_SIZE - write);
    RtlCopyMemory(Dev->Ring + write, Data, first);
    RtlCopyMemory(Dev->Ring, Data + first, Length - first);
    Dev->RingFill += Length;
    request = Hsa2dpPcmServeLocked(Dev, &bytes);
    WdfSpinLockRelease(Dev->Lock);

    if (request != NULL) {
        WdfRequestCompleteWithInformation(request, STATUS_SUCCESS, bytes);
    }
}

_Use_decl_annotations_
VOID Hsa2dpPcmFlushReaders(PHSA2DP_DEVICE Dev)
{
    for (;;) {
        WDFREQUEST request;
        ULONG_PTR bytes = 0;
        WdfSpinLockAcquire(Dev->Lock);
        request = Hsa2dpPcmServeLocked(Dev, &bytes);
        WdfSpinLockRelease(Dev->Lock);
        if (request == NULL) {
            break;
        }
        WdfRequestCompleteWithInformation(request, STATUS_SUCCESS, bytes);
    }
}

_IRQL_requires_max_(DISPATCH_LEVEL)
static VOID Hsa2dpListDevices(_In_ WDFREQUEST Request)
{
    HSA2DP_DEVICE_LIST list;
    KIRQL irql;

    RtlZeroMemory(&list, sizeof(list));
    list.Version = HSA2DP_INTERFACE_VERSION;
    KeAcquireSpinLock(&g_ListLock, &irql);
    for (ULONG i = 0; i < HSA2DP_MAX_DEVICES; i++) {
        PHSA2DP_DEVICE dev = g_Devices[i];
        if (dev == NULL || dev->Removed || dev->Address == 0) {
            continue;
        }
        HSA2DP_DEVICE_INFO* info = &list.Devices[list.Count++];
        info->Address = dev->Address;
        info->Flags = (dev->Channels[0].State == ChannelConnected ? HSA2DP_FLAG_SIGNALLING_OPEN : 0) |
                      (dev->Channels[1].State == ChannelConnected ? HSA2DP_FLAG_MEDIA_OPEN : 0) |
                      (dev->Playing ? HSA2DP_FLAG_PLAYING : 0);
    }
    KeReleaseSpinLock(&g_ListLock, irql);
    Hsa2dpCompleteWith(Request, &list, sizeof(list));
}

_Use_decl_annotations_
static VOID Hsa2dpEvtControlIoctl(
    WDFQUEUE Queue, WDFREQUEST Request, size_t OutputLength, size_t InputLength, ULONG IoControlCode)
{
    HSA2DP_TARGET* target = NULL;
    size_t inSize = 0;
    PHSA2DP_DEVICE dev;
    NTSTATUS status;

    UNREFERENCED_PARAMETER(Queue);
    UNREFERENCED_PARAMETER(OutputLength);
    UNREFERENCED_PARAMETER(InputLength);

    if (IoControlCode == IOCTL_HSA2DP_LIST_DEVICES) {
        Hsa2dpListDevices(Request);
        return;
    }

    status = WdfRequestRetrieveInputBuffer(Request, sizeof(HSA2DP_TARGET), (PVOID*)&target, &inSize);
    if (!NT_SUCCESS(status)) {
        WdfRequestComplete(Request, status);
        return;
    }
    if (IoControlCode == IOCTL_HSA2DP_SET_STATUS) {
        if (inSize < sizeof(HSA2DP_STATUS)) {
            WdfRequestComplete(Request, STATUS_INVALID_PARAMETER);
            return;
        }
        HSA2DP_STATUS* s = (HSA2DP_STATUS*)target;
        dev = Hsa2dpLookup(s->Address);
        if (dev == NULL) {
            WdfRequestComplete(Request, STATUS_NO_SUCH_DEVICE);
            return;
        }
        dev->LatencyMs = min(s->LatencyMs, 2000UL);
        WdfObjectDereference(dev->Device);
        WdfRequestComplete(Request, STATUS_SUCCESS);
        return;
    }

    dev = Hsa2dpLookup(target->Address);
    if (dev == NULL) {
        WdfRequestComplete(Request, STATUS_NO_SUCH_DEVICE);
        return;
    }
    ULONG channel = target->Channel;
    if (channel > HSA2DP_CHANNEL_MEDIA) {
        WdfObjectDereference(dev->Device);
        WdfRequestComplete(Request, STATUS_INVALID_PARAMETER);
        return;
    }

    switch (IoControlCode) {
    case IOCTL_HSA2DP_WAIT_EVENT: {
        HSA2DP_EVENT event;
        BOOLEAN have = FALSE;
        WdfSpinLockAcquire(dev->Lock);
        if (dev->EventCount > 0) {
            event = dev->Events[dev->EventHead];
            dev->EventHead = (dev->EventHead + 1) % HSA2DP_EVENT_QUEUE;
            dev->EventCount--;
            have = TRUE;
        } else {
            status = Hsa2dpForwardLocked(Request, dev->EventQueue);
        }
        WdfSpinLockRelease(dev->Lock);
        if (have) {
            Hsa2dpCompleteWith(Request, &event, sizeof(event));
        } else if (!NT_SUCCESS(status)) {
            WdfRequestComplete(Request, status);
        }
        break;
    }
    case IOCTL_HSA2DP_RECEIVE: {
        UCHAR* data = NULL;
        ULONG length = 0;
        WdfSpinLockAcquire(dev->Lock);
        if (dev->SignalCount > 0) {
            PVOID buffer;
            size_t size;
            length = dev->SignalLength[dev->SignalHead];
            status = WdfRequestRetrieveOutputBuffer(Request, length, &buffer, &size);
            if (NT_SUCCESS(status)) {
                data = (UCHAR*)buffer;
                RtlCopyMemory(data, dev->Signals[dev->SignalHead], length);
                dev->SignalHead = (dev->SignalHead + 1) % HSA2DP_SIGNAL_QUEUE;
                dev->SignalCount--;
            }
        } else {
            status = Hsa2dpForwardLocked(Request, dev->ReceiveQueue);
            if (NT_SUCCESS(status)) {
                status = STATUS_PENDING;
            }
        }
        WdfSpinLockRelease(dev->Lock);
        if (status != STATUS_PENDING) {
            WdfRequestCompleteWithInformation(Request, status, NT_SUCCESS(status) ? length : 0);
        }
        break;
    }
    case IOCTL_HSA2DP_READ_PCM: {
        WDFREQUEST served;
        ULONG_PTR bytes = 0;
        WdfSpinLockAcquire(dev->Lock);
        status = Hsa2dpForwardLocked(Request, dev->PcmQueue);
        served = NT_SUCCESS(status) ? Hsa2dpPcmServeLocked(dev, &bytes) : NULL;
        WdfSpinLockRelease(dev->Lock);
        if (!NT_SUCCESS(status)) {
            WdfRequestComplete(Request, status);
        } else if (served != NULL) {
            WdfRequestCompleteWithInformation(served, STATUS_SUCCESS, bytes);
        }
        break;
    }
    case IOCTL_HSA2DP_CONNECT: {
        HSA2DP_CHANNEL_INFO info = { 0, 0 };
        BOOLEAN connected = FALSE;
        BOOLEAN start = FALSE;
        WdfSpinLockAcquire(dev->Lock);
        PHSA2DP_CHANNEL ch = &dev->Channels[channel];
        if (ch->State == ChannelConnected) {
            info.InMtu = ch->InMtu;
            info.OutMtu = ch->OutMtu;
            connected = TRUE;
        } else {
            status = Hsa2dpForwardLocked(Request, ch->ConnectQueue);
            start = NT_SUCCESS(status) && ch->State == ChannelClosed;
        }
        WdfSpinLockRelease(dev->Lock);
        if (connected) {
            Hsa2dpCompleteWith(Request, &info, sizeof(info));
        } else if (!NT_SUCCESS(status)) {
            WdfRequestComplete(Request, status);
        } else if (start) {
            /* Failures complete the queued request from bth.cpp. */
            (VOID)Hsa2dpBthConnect(dev, channel);
        }
        break;
    }
    case IOCTL_HSA2DP_DISCONNECT:
        Hsa2dpBthDisconnect(dev, channel);
        WdfRequestComplete(Request, STATUS_SUCCESS);
        break;
    case IOCTL_HSA2DP_SEND: {
        ULONG length = target->Length;
        ULONG limit = channel == HSA2DP_CHANNEL_SIGNALLING ? HSA2DP_MAX_SIGNAL_PACKET : HSA2DP_MAX_MEDIA_PACKET;
        if (length == 0 || length > limit || inSize < sizeof(HSA2DP_TARGET) + length) {
            WdfRequestComplete(Request, STATUS_INVALID_PARAMETER);
            break;
        }
        status = Hsa2dpBthSend(dev, channel, Request, (const UCHAR*)(target + 1), length);
        if (!NT_SUCCESS(status)) {
            WdfRequestComplete(Request, status);
        }
        break;
    }
    default:
        WdfRequestComplete(Request, STATUS_INVALID_DEVICE_REQUEST);
        break;
    }

    WdfObjectDereference(dev->Device);
}
