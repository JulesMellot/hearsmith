/*
 * L2CAP side: the AVDTP signalling and media channels of one headset.
 * Follows the structure of the bthecho sample (MIT).
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
#include "hsa2dp.h"

/* MTU ranges offered in L2CAP configuration. */
#define HSA2DP_MTU_MIN 48
#define HSA2DP_MTU_IN_PREFERRED 672
#define HSA2DP_MTU_OUT_PREFERRED 1024

/* PFNBTHPORT_INDICATION_CALLBACK; called at IRQL <= DISPATCH_LEVEL. */
_IRQL_requires_max_(DISPATCH_LEVEL)
static void Hsa2dpServerIndication(
    _In_opt_ PVOID Context, _In_ INDICATION_CODE Indication, _In_ PINDICATION_PARAMETERS Parameters);
_IRQL_requires_max_(DISPATCH_LEVEL)
static void Hsa2dpChannelIndication(
    _In_opt_ PVOID Context, _In_ INDICATION_CODE Indication, _In_ PINDICATION_PARAMETERS Parameters);
static EVT_WDF_REQUEST_COMPLETION_ROUTINE Hsa2dpOpenComplete;
static EVT_WDF_REQUEST_COMPLETION_ROUTINE Hsa2dpCloseComplete;
static EVT_WDF_REQUEST_COMPLETION_ROUTINE Hsa2dpReadComplete;
static EVT_WDF_REQUEST_COMPLETION_ROUTINE Hsa2dpSendComplete;
static EVT_WDF_REQUEST_COMPLETION_ROUTINE Hsa2dpRejectComplete;

_IRQL_requires_max_(DISPATCH_LEVEL)
static NTSTATUS Hsa2dpSendBrbAsync(
    _In_ PHSA2DP_DEVICE Dev,
    _In_ WDFREQUEST Request,
    _In_ WDFMEMORY Memory,
    _In_ PFN_WDF_REQUEST_COMPLETION_ROUTINE Completion,
    _In_opt_ WDFCONTEXT Context)
{
    WDF_REQUEST_REUSE_PARAMS reuse;
    NTSTATUS status;

    WDF_REQUEST_REUSE_PARAMS_INIT(&reuse, WDF_REQUEST_REUSE_NO_FLAGS, STATUS_NOT_SUPPORTED);
    status = WdfRequestReuse(Request, &reuse);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    status = WdfIoTargetFormatRequestForInternalIoctlOthers(
        Dev->IoTarget, Request, IOCTL_INTERNAL_BTH_SUBMIT_BRB, Memory, NULL, NULL, NULL, NULL, NULL);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    WdfRequestSetCompletionRoutine(Request, Completion, Context);
    if (!WdfRequestSend(Request, Dev->IoTarget, WDF_NO_SEND_OPTIONS)) {
        return WdfRequestGetStatus(Request);
    }
    return STATUS_SUCCESS;
}

_IRQL_requires_(PASSIVE_LEVEL)
static NTSTATUS Hsa2dpSendBrbSync(_In_ PHSA2DP_DEVICE Dev, _In_ PBRB Brb, _In_ ULONG Size)
{
    WDF_MEMORY_DESCRIPTOR desc;
    WDF_MEMORY_DESCRIPTOR_INIT_BUFFER(&desc, Brb, Size);
    return WdfIoTargetSendInternalIoctlOthersSynchronously(
        Dev->IoTarget, NULL, IOCTL_INTERNAL_BTH_SUBMIT_BRB, &desc, NULL, NULL, NULL, NULL);
}

/* Completes every pending IOCTL_HSA2DP_CONNECT of a channel. */
_IRQL_requires_max_(DISPATCH_LEVEL)
static VOID Hsa2dpCompleteConnects(_In_ PHSA2DP_CHANNEL Ch, _In_ NTSTATUS Status)
{
    HSA2DP_CHANNEL_INFO info = { Ch->InMtu, Ch->OutMtu };

    for (;;) {
        WDFREQUEST request;
        WdfSpinLockAcquire(Ch->Owner->Lock);
        if (Ch->ConnectQueue == NULL || !NT_SUCCESS(WdfIoQueueRetrieveNextRequest(Ch->ConnectQueue, &request))) {
            request = NULL;
        }
        WdfSpinLockRelease(Ch->Owner->Lock);
        if (request == NULL) {
            return;
        }
        if (NT_SUCCESS(Status)) {
            PVOID buffer;
            NTSTATUS status = WdfRequestRetrieveOutputBuffer(request, sizeof(info), &buffer, NULL);
            if (NT_SUCCESS(status)) {
                RtlCopyMemory(buffer, &info, sizeof(info));
            }
            WdfRequestCompleteWithInformation(request, status, NT_SUCCESS(status) ? sizeof(info) : 0);
        } else {
            WdfRequestComplete(request, Status);
        }
    }
}

_IRQL_requires_max_(DISPATCH_LEVEL)
static VOID Hsa2dpStartReader(_In_ PHSA2DP_CHANNEL Ch)
{
    PHSA2DP_DEVICE dev = Ch->Owner;
    struct _BRB_L2CA_ACL_TRANSFER* brb = &Ch->ReadBrb;
    NTSTATUS status;

    WdfSpinLockAcquire(dev->Lock);
    if (Ch->State != ChannelConnected || Ch->ReaderBusy || Ch->ReadRequest == NULL) {
        WdfSpinLockRelease(dev->Lock);
        return;
    }
    Ch->ReaderBusy = TRUE;
    KeClearEvent(&Ch->ReaderIdle);
    dev->Profile.BthReuseBrb((PBRB)brb, BRB_L2CA_ACL_TRANSFER);
    brb->BtAddress = dev->Address;
    brb->ChannelHandle = Ch->Handle;
    brb->TransferFlags = ACL_TRANSFER_DIRECTION_IN | ACL_SHORT_TRANSFER_OK;
    brb->BufferSize = sizeof(Ch->ReadBuffer);
    brb->Buffer = Ch->ReadBuffer;
    brb->BufferMDL = NULL;
    brb->Timeout = 0;
    WdfSpinLockRelease(dev->Lock);

    status = Hsa2dpSendBrbAsync(dev, Ch->ReadRequest, Ch->ReadMemory, Hsa2dpReadComplete, Ch);
    if (!NT_SUCCESS(status)) {
        WdfSpinLockAcquire(dev->Lock);
        Ch->ReaderBusy = FALSE;
        KeSetEvent(&Ch->ReaderIdle, IO_NO_INCREMENT, FALSE);
        WdfSpinLockRelease(dev->Lock);
    }
}

_Use_decl_annotations_
static VOID Hsa2dpReadComplete(
    WDFREQUEST Request, WDFIOTARGET Target, PWDF_REQUEST_COMPLETION_PARAMS Params, WDFCONTEXT Context)
{
    PHSA2DP_CHANNEL ch = (PHSA2DP_CHANNEL)Context;
    PHSA2DP_DEVICE dev = ch->Owner;
    NTSTATUS status = Params->IoStatus.Status;

    UNREFERENCED_PARAMETER(Request);
    UNREFERENCED_PARAMETER(Target);

    if (NT_SUCCESS(status)) {
        ULONG length = min(ch->ReadBrb.BufferSize, (ULONG)sizeof(ch->ReadBuffer));
        Hsa2dpDeliverSignal(dev, ch->ReadBuffer, length);
    }

    WdfSpinLockAcquire(dev->Lock);
    ch->ReaderBusy = FALSE;
    KeSetEvent(&ch->ReaderIdle, IO_NO_INCREMENT, FALSE);
    WdfSpinLockRelease(dev->Lock);

    if (NT_SUCCESS(status)) {
        Hsa2dpStartReader(ch);
    }
}

_IRQL_requires_max_(DISPATCH_LEVEL)
static VOID Hsa2dpFillConfig(_Inout_ struct _BRB_L2CA_OPEN_CHANNEL* Brb, _In_ PHSA2DP_CHANNEL Ch)
{
    PHSA2DP_DEVICE dev = Ch->Owner;

    Brb->BtAddress = dev->Address;
    Brb->ChannelFlags = CF_ROLE_EITHER;
    Brb->ConfigOut.Flags = CFG_MTU;
    Brb->ConfigOut.Mtu.Min = HSA2DP_MTU_MIN;
    Brb->ConfigOut.Mtu.Preferred = HSA2DP_MTU_OUT_PREFERRED;
    Brb->ConfigOut.Mtu.Max = HSA2DP_MAX_MEDIA_PACKET;
    Brb->ConfigIn.Flags = CFG_MTU;
    Brb->ConfigIn.Mtu.Min = HSA2DP_MTU_MIN;
    Brb->ConfigIn.Mtu.Preferred = HSA2DP_MTU_IN_PREFERRED;
    Brb->ConfigIn.Mtu.Max = HSA2DP_MAX_SIGNAL_PACKET;
    Brb->CallbackFlags = CALLBACK_DISCONNECT;
    Brb->Callback = Hsa2dpChannelIndication;
    Brb->CallbackContext = Ch;
    Brb->ReferenceObject = (PVOID)WdfDeviceWdmGetDeviceObject(dev->Device);
    Brb->IncomingQueueDepth = 50;
}

_Use_decl_annotations_
NTSTATUS Hsa2dpBthConnect(PHSA2DP_DEVICE Dev, ULONG Channel)
{
    PHSA2DP_CHANNEL ch = &Dev->Channels[Channel];
    struct _BRB_L2CA_OPEN_CHANNEL* brb = &ch->Brb.Open;
    NTSTATUS status;

    WdfSpinLockAcquire(Dev->Lock);
    if (!Dev->ProfileValid || Dev->Removed) {
        WdfSpinLockRelease(Dev->Lock);
        Hsa2dpCompleteConnects(ch, STATUS_DEVICE_NOT_READY);
        return STATUS_DEVICE_NOT_READY;
    }
    if (ch->State != ChannelClosed) {
        /* Already on its way: the queued request completes with it. */
        WdfSpinLockRelease(Dev->Lock);
        return STATUS_PENDING;
    }
    ch->State = ChannelConnecting;
    ch->CloseRequested = FALSE;
    KeClearEvent(&ch->Idle);
    Dev->Profile.BthReuseBrb((PBRB)brb, BRB_L2CA_OPEN_CHANNEL);
    brb->Psm = HSA2DP_PSM_AVDTP;
    Hsa2dpFillConfig(brb, ch);
    WdfSpinLockRelease(Dev->Lock);

    status = Hsa2dpSendBrbAsync(Dev, ch->BrbRequest, ch->BrbMemory, Hsa2dpOpenComplete, ch);
    if (!NT_SUCCESS(status)) {
        WdfSpinLockAcquire(Dev->Lock);
        ch->State = ChannelClosed;
        KeSetEvent(&ch->Idle, IO_NO_INCREMENT, FALSE);
        WdfSpinLockRelease(Dev->Lock);
        Hsa2dpCompleteConnects(ch, status);
    }
    return status;
}

/* Starts closing a connected channel; caller holds the lock. Returns TRUE
   when the close BRB must be sent (outside the lock). */
_IRQL_requires_max_(DISPATCH_LEVEL)
static BOOLEAN Hsa2dpBeginCloseLocked(_In_ PHSA2DP_CHANNEL Ch)
{
    PHSA2DP_DEVICE dev = Ch->Owner;
    struct _BRB_L2CA_CLOSE_CHANNEL* brb = &Ch->Brb.Close;

    if (Ch->State == ChannelConnecting) {
        Ch->CloseRequested = TRUE;
        return FALSE;
    }
    if (Ch->State != ChannelConnected) {
        return FALSE;
    }
    Ch->State = ChannelClosing;
    KeClearEvent(&Ch->Idle);
    dev->Profile.BthReuseBrb((PBRB)brb, BRB_L2CA_CLOSE_CHANNEL);
    brb->BtAddress = dev->Address;
    brb->ChannelHandle = Ch->Handle;
    return TRUE;
}

_IRQL_requires_max_(DISPATCH_LEVEL)
static VOID Hsa2dpSendClose(_In_ PHSA2DP_CHANNEL Ch)
{
    NTSTATUS status = Hsa2dpSendBrbAsync(Ch->Owner, Ch->BrbRequest, Ch->BrbMemory, Hsa2dpCloseComplete, Ch);
    if (!NT_SUCCESS(status)) {
        /* The port already dropped the channel; treat it as closed. */
        WDF_REQUEST_COMPLETION_PARAMS params;
        WDF_REQUEST_COMPLETION_PARAMS_INIT(&params);
        params.IoStatus.Status = status;
        Hsa2dpCloseComplete(Ch->BrbRequest, Ch->Owner->IoTarget, &params, Ch);
    }
}

_Use_decl_annotations_
static VOID Hsa2dpOpenComplete(
    WDFREQUEST Request, WDFIOTARGET Target, PWDF_REQUEST_COMPLETION_PARAMS Params, WDFCONTEXT Context)
{
    PHSA2DP_CHANNEL ch = (PHSA2DP_CHANNEL)Context;
    PHSA2DP_DEVICE dev = ch->Owner;
    NTSTATUS status = Params->IoStatus.Status;
    BOOLEAN close = FALSE;

    UNREFERENCED_PARAMETER(Request);
    UNREFERENCED_PARAMETER(Target);

    WdfSpinLockAcquire(dev->Lock);
    if (NT_SUCCESS(status)) {
        struct _BRB_L2CA_OPEN_CHANNEL* brb = &ch->Brb.Open;
        ch->Handle = brb->ChannelHandle;
        ch->OutMtu = (USHORT)min((ULONG)brb->OutResults.Params.Mtu, (ULONG)HSA2DP_MAX_MEDIA_PACKET);
        ch->InMtu = (USHORT)min((ULONG)brb->InResults.Params.Mtu, (ULONG)HSA2DP_MAX_SIGNAL_PACKET);
        ch->State = ChannelConnected;
        if (ch->CloseRequested || dev->Removed) {
            close = Hsa2dpBeginCloseLocked(ch);
        }
    } else {
        ch->State = ChannelClosed;
        ch->Handle = NULL;
    }
    if (!close) {
        KeSetEvent(&ch->Idle, IO_NO_INCREMENT, FALSE);
    }
    WdfSpinLockRelease(dev->Lock);

    if (close) {
        Hsa2dpCompleteConnects(ch, STATUS_CANCELLED);
        Hsa2dpSendClose(ch);
        return;
    }
    Hsa2dpCompleteConnects(ch, status);
    if (NT_SUCCESS(status)) {
        Hsa2dpPostEvent(
            dev,
            ch->Index == HSA2DP_CHANNEL_SIGNALLING ? Hsa2dpEventSignallingConnected : Hsa2dpEventMediaConnected,
            ch->OutMtu);
        if (ch->Index == HSA2DP_CHANNEL_SIGNALLING) {
            Hsa2dpStartReader(ch);
        }
    }
}

_Use_decl_annotations_
static VOID Hsa2dpCloseComplete(
    WDFREQUEST Request, WDFIOTARGET Target, PWDF_REQUEST_COMPLETION_PARAMS Params, WDFCONTEXT Context)
{
    PHSA2DP_CHANNEL ch = (PHSA2DP_CHANNEL)Context;
    PHSA2DP_DEVICE dev = ch->Owner;

    UNREFERENCED_PARAMETER(Request);
    UNREFERENCED_PARAMETER(Target);
    UNREFERENCED_PARAMETER(Params);

    WdfSpinLockAcquire(dev->Lock);
    ch->State = ChannelClosed;
    ch->Handle = NULL;
    ch->CloseRequested = FALSE;
    KeSetEvent(&ch->Idle, IO_NO_INCREMENT, FALSE);
    WdfSpinLockRelease(dev->Lock);

    Hsa2dpPostEvent(
        dev,
        ch->Index == HSA2DP_CHANNEL_SIGNALLING ? Hsa2dpEventSignallingDisconnected : Hsa2dpEventMediaDisconnected,
        0);

    /* Someone asked to connect again while we were closing. */
    BOOLEAN again = FALSE;
    WdfSpinLockAcquire(dev->Lock);
    if (ch->ConnectQueue != NULL && !dev->Removed) {
        WDF_IO_QUEUE_STATE state = WdfIoQueueGetState(ch->ConnectQueue, NULL, NULL);
        again = !WDF_IO_QUEUE_IDLE(state);
    }
    WdfSpinLockRelease(dev->Lock);
    if (again) {
        (VOID)Hsa2dpBthConnect(dev, ch->Index);
    }
}

_Use_decl_annotations_
VOID Hsa2dpBthDisconnect(PHSA2DP_DEVICE Dev, ULONG Channel)
{
    PHSA2DP_CHANNEL ch = &Dev->Channels[Channel];
    BOOLEAN send;

    WdfSpinLockAcquire(Dev->Lock);
    send = Hsa2dpBeginCloseLocked(ch);
    WdfSpinLockRelease(Dev->Lock);
    if (send) {
        Hsa2dpSendClose(ch);
    }
}

_Use_decl_annotations_
static void Hsa2dpChannelIndication(PVOID Context, INDICATION_CODE Indication, PINDICATION_PARAMETERS Parameters)
{
    PHSA2DP_CHANNEL ch = (PHSA2DP_CHANNEL)Context;

    UNREFERENCED_PARAMETER(Parameters);
    if (ch != NULL && Indication == IndicationRemoteDisconnect) {
        /* The handle must still be closed on our side. */
        Hsa2dpBthDisconnect(ch->Owner, ch->Index);
    }
}

_Use_decl_annotations_
static VOID Hsa2dpRejectComplete(
    WDFREQUEST Request, WDFIOTARGET Target, PWDF_REQUEST_COMPLETION_PARAMS Params, WDFCONTEXT Context)
{
    UNREFERENCED_PARAMETER(Target);
    UNREFERENCED_PARAMETER(Params);
    UNREFERENCED_PARAMETER(Context);
    WdfObjectDelete(Request);
}

/* Refuses an incoming connection we cannot take. Best effort: if this
   fails the remote side times out. */
_IRQL_requires_max_(DISPATCH_LEVEL)
static VOID Hsa2dpRejectIncoming(_In_ PHSA2DP_DEVICE Dev, _In_ PINDICATION_PARAMETERS Params)
{
    WDF_OBJECT_ATTRIBUTES attributes;
    WDFREQUEST request;
    WDFMEMORY memory;
    PHSA2DP_SEND_CONTEXT ctx;
    struct _BRB_L2CA_OPEN_CHANNEL* brb;

    WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&attributes, HSA2DP_SEND_CONTEXT);
    attributes.ParentObject = Dev->Device;
    if (!NT_SUCCESS(WdfRequestCreate(&attributes, Dev->IoTarget, &request))) {
        return;
    }
    ctx = GetSendContext(request);
    ctx->Owner = Dev;
    brb = &ctx->Brb.Open;
    Dev->Profile.BthInitializeBrb((PBRB)brb, BRB_L2CA_OPEN_CHANNEL_RESPONSE);
    brb->BtAddress = Params->BtAddress;
    brb->Psm = Params->Parameters.Connect.Request.PSM;
    brb->ChannelHandle = Params->ConnectionHandle;
    brb->Response = CONNECT_RSP_RESULT_NO_RESOURCES;

    WDF_OBJECT_ATTRIBUTES_INIT(&attributes);
    attributes.ParentObject = request;
    if (!NT_SUCCESS(WdfMemoryCreatePreallocated(&attributes, brb, sizeof(*brb), &memory)) ||
        !NT_SUCCESS(Hsa2dpSendBrbAsync(Dev, request, memory, Hsa2dpRejectComplete, NULL))) {
        WdfObjectDelete(request);
    }
}

_IRQL_requires_max_(DISPATCH_LEVEL)
static VOID Hsa2dpAcceptIncoming(_In_ PHSA2DP_DEVICE Dev, _In_ PINDICATION_PARAMETERS Params)
{
    PHSA2DP_CHANNEL ch = NULL;
    NTSTATUS status;

    WdfSpinLockAcquire(Dev->Lock);
    if (!Dev->Removed && Params->BtAddress == Dev->Address) {
        if (Dev->Channels[HSA2DP_CHANNEL_SIGNALLING].State == ChannelClosed) {
            ch = &Dev->Channels[HSA2DP_CHANNEL_SIGNALLING];
        } else if (Dev->Channels[HSA2DP_CHANNEL_SIGNALLING].State == ChannelConnected &&
                   Dev->Channels[HSA2DP_CHANNEL_MEDIA].State == ChannelClosed) {
            ch = &Dev->Channels[HSA2DP_CHANNEL_MEDIA];
        }
        /* Otherwise our own signalling connect is in flight (collision):
           refuse, ours wins. */
    }
    if (ch != NULL) {
        struct _BRB_L2CA_OPEN_CHANNEL* brb = &ch->Brb.Open;
        ch->State = ChannelConnecting;
        ch->CloseRequested = FALSE;
        KeClearEvent(&ch->Idle);
        Dev->Profile.BthReuseBrb((PBRB)brb, BRB_L2CA_OPEN_CHANNEL_RESPONSE);
        Hsa2dpFillConfig(brb, ch);
        brb->BtAddress = Params->BtAddress;
        brb->Psm = Params->Parameters.Connect.Request.PSM;
        brb->ChannelHandle = Params->ConnectionHandle;
        brb->Response = CONNECT_RSP_RESULT_SUCCESS;
    }
    WdfSpinLockRelease(Dev->Lock);

    if (ch == NULL) {
        Hsa2dpRejectIncoming(Dev, Params);
        return;
    }
    status = Hsa2dpSendBrbAsync(Dev, ch->BrbRequest, ch->BrbMemory, Hsa2dpOpenComplete, ch);
    if (!NT_SUCCESS(status)) {
        WdfSpinLockAcquire(Dev->Lock);
        ch->State = ChannelClosed;
        KeSetEvent(&ch->Idle, IO_NO_INCREMENT, FALSE);
        WdfSpinLockRelease(Dev->Lock);
    }
}

_Use_decl_annotations_
static void Hsa2dpServerIndication(PVOID Context, INDICATION_CODE Indication, PINDICATION_PARAMETERS Parameters)
{
    PHSA2DP_DEVICE dev = (PHSA2DP_DEVICE)Context;

    if (dev == NULL || Parameters == NULL) {
        return;
    }
    if (Indication == IndicationRemoteConnect && Parameters->Parameters.Connect.Request.PSM == HSA2DP_PSM_AVDTP) {
        Hsa2dpAcceptIncoming(dev, Parameters);
    }
}

_Use_decl_annotations_
static VOID Hsa2dpSendComplete(
    WDFREQUEST Request, WDFIOTARGET Target, PWDF_REQUEST_COMPLETION_PARAMS Params, WDFCONTEXT Context)
{
    PHSA2DP_SEND_CONTEXT ctx = GetSendContext(Request);
    NTSTATUS status = Params->IoStatus.Status;

    UNREFERENCED_PARAMETER(Target);
    UNREFERENCED_PARAMETER(Context);

    WdfRequestCompleteWithInformation(ctx->Original, status, NT_SUCCESS(status) ? ctx->Length : 0);
    WdfObjectDelete(Request);
}

_Use_decl_annotations_
NTSTATUS Hsa2dpBthSend(PHSA2DP_DEVICE Dev, ULONG Channel, WDFREQUEST Original, const UCHAR* Data, ULONG Length)
{
    PHSA2DP_CHANNEL ch = &Dev->Channels[Channel];
    WDF_OBJECT_ATTRIBUTES attributes;
    WDFREQUEST request;
    WDFMEMORY memory;
    PHSA2DP_SEND_CONTEXT ctx;
    struct _BRB_L2CA_ACL_TRANSFER* brb;
    L2CAP_CHANNEL_HANDLE handle;
    NTSTATUS status;

    WdfSpinLockAcquire(Dev->Lock);
    handle = ch->State == ChannelConnected ? ch->Handle : NULL;
    BOOLEAN fits = Length <= ch->OutMtu;
    WdfSpinLockRelease(Dev->Lock);
    if (handle == NULL) {
        return STATUS_DEVICE_NOT_CONNECTED;
    }
    if (!fits) {
        return STATUS_BUFFER_OVERFLOW;
    }

    WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&attributes, HSA2DP_SEND_CONTEXT);
    attributes.ParentObject = Dev->Device;
    status = WdfRequestCreate(&attributes, Dev->IoTarget, &request);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    ctx = GetSendContext(request);
    ctx->Owner = Dev;
    ctx->Original = Original;
    ctx->Length = Length;
    brb = &ctx->Brb.Acl;
    Dev->Profile.BthInitializeBrb((PBRB)brb, BRB_L2CA_ACL_TRANSFER);
    brb->BtAddress = Dev->Address;
    brb->ChannelHandle = handle;
    brb->TransferFlags = ACL_TRANSFER_DIRECTION_OUT;
    brb->BufferSize = Length;
    /* The IOCTL's system buffer stays valid until we complete it. */
    brb->Buffer = (PVOID)Data;
    brb->BufferMDL = NULL;

    WDF_OBJECT_ATTRIBUTES_INIT(&attributes);
    attributes.ParentObject = request;
    status = WdfMemoryCreatePreallocated(&attributes, brb, sizeof(*brb), &memory);
    if (NT_SUCCESS(status)) {
        status = Hsa2dpSendBrbAsync(Dev, request, memory, Hsa2dpSendComplete, NULL);
    }
    if (!NT_SUCCESS(status)) {
        WdfObjectDelete(request);
    }
    return status;
}

_IRQL_requires_(PASSIVE_LEVEL)
static NTSTATUS Hsa2dpCreateBrbRequest(
    _In_ PHSA2DP_DEVICE Dev, _In_ PVOID Brb, _In_ size_t Size, _Out_ WDFREQUEST* Request, _Out_ WDFMEMORY* Memory)
{
    WDF_OBJECT_ATTRIBUTES attributes;
    NTSTATUS status;

    WDF_OBJECT_ATTRIBUTES_INIT(&attributes);
    attributes.ParentObject = Dev->Device;
    status = WdfRequestCreate(&attributes, Dev->IoTarget, Request);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    WDF_OBJECT_ATTRIBUTES_INIT(&attributes);
    attributes.ParentObject = *Request;
    status = WdfMemoryCreatePreallocated(&attributes, Brb, Size, Memory);
    if (!NT_SUCCESS(status)) {
        WdfObjectDelete(*Request);
        *Request = NULL;
    }
    return status;
}

/* Not paged: takes the device spin lock. */
_Use_decl_annotations_
NTSTATUS Hsa2dpBthStart(PHSA2DP_DEVICE Dev)
{
    WDF_MEMORY_DESCRIPTOR out;
    BTH_DEVICE_INFO info;
    struct _BRB_L2CA_REGISTER_SERVER brb;
    NTSTATUS status;


    if (!Dev->ProfileValid) {
        status = WdfFdoQueryForInterface(
            Dev->Device,
            &GUID_BTHDDI_PROFILE_DRIVER_INTERFACE,
            (PINTERFACE)&Dev->Profile,
            sizeof(Dev->Profile),
            BTHDDI_PROFILE_DRIVER_INTERFACE_VERSION_FOR_QI,
            NULL);
        if (!NT_SUCCESS(status)) {
            return status;
        }
        Dev->ProfileValid = TRUE;
    }

    /* Which headset are we? (BTHENUM knows.) */
    RtlZeroMemory(&info, sizeof(info));
    WDF_MEMORY_DESCRIPTOR_INIT_BUFFER(&out, &info, sizeof(info));
    status = WdfIoTargetSendInternalIoctlSynchronously(
        Dev->IoTarget, NULL, IOCTL_INTERNAL_BTHENUM_GET_DEVINFO, NULL, &out, NULL, NULL);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    Dev->Address = info.address;

    for (ULONG i = 0; i < 2; i++) {
        PHSA2DP_CHANNEL ch = &Dev->Channels[i];
        if (ch->BrbRequest == NULL) {
            status = Hsa2dpCreateBrbRequest(Dev, &ch->Brb, sizeof(ch->Brb), &ch->BrbRequest, &ch->BrbMemory);
            if (!NT_SUCCESS(status)) {
                return status;
            }
        }
    }
    PHSA2DP_CHANNEL sig = &Dev->Channels[HSA2DP_CHANNEL_SIGNALLING];
    if (sig->ReadRequest == NULL) {
        status = Hsa2dpCreateBrbRequest(Dev, &sig->ReadBrb, sizeof(sig->ReadBrb), &sig->ReadRequest, &sig->ReadMemory);
        if (!NT_SUCCESS(status)) {
            return status;
        }
    }

    /* Incoming AVDTP connections, from this headset only. */
    RtlZeroMemory(&brb, sizeof(brb));
    Dev->Profile.BthInitializeBrb((PBRB)&brb, BRB_L2CA_REGISTER_SERVER);
    brb.BtAddress = Dev->Address;
    brb.PSM = HSA2DP_PSM_AVDTP;
    brb.IndicationFlags = 0;
    brb.IndicationCallback = Hsa2dpServerIndication;
    brb.IndicationCallbackContext = Dev;
    brb.ReferenceObject = (PVOID)WdfDeviceWdmGetDeviceObject(Dev->Device);
    status = Hsa2dpSendBrbSync(Dev, (PBRB)&brb, sizeof(brb));
    if (!NT_SUCCESS(status)) {
        return status;
    }
    Dev->ServerHandle = brb.ServerHandle;

    WdfSpinLockAcquire(Dev->Lock);
    Dev->Removed = FALSE;
    WdfSpinLockRelease(Dev->Lock);
    return STATUS_SUCCESS;
}

/* Not paged: takes the device spin lock. */
_Use_decl_annotations_
VOID Hsa2dpBthStop(PHSA2DP_DEVICE Dev)
{
    WdfSpinLockAcquire(Dev->Lock);
    Dev->Removed = TRUE;
    WdfSpinLockRelease(Dev->Lock);

    if (Dev->ServerHandle != NULL) {
        struct _BRB_L2CA_UNREGISTER_SERVER brb;
        RtlZeroMemory(&brb, sizeof(brb));
        Dev->Profile.BthInitializeBrb((PBRB)&brb, BRB_L2CA_UNREGISTER_SERVER);
        brb.BtAddress = Dev->Address;
        brb.Psm = HSA2DP_PSM_AVDTP;
        brb.ServerHandle = Dev->ServerHandle;
        (VOID)Hsa2dpSendBrbSync(Dev, (PBRB)&brb, sizeof(brb));
        Dev->ServerHandle = NULL;
    }

    /* Media first, then signalling (AVDTP order). An open in flight closes
       itself on completion because Removed is set. */
    for (LONG i = HSA2DP_CHANNEL_MEDIA; i >= HSA2DP_CHANNEL_SIGNALLING; i--) {
        PHSA2DP_CHANNEL ch = &Dev->Channels[i];
        (VOID)KeWaitForSingleObject(&ch->Idle, Executive, KernelMode, FALSE, NULL);
        Hsa2dpBthDisconnect(Dev, (ULONG)i);
        (VOID)KeWaitForSingleObject(&ch->Idle, Executive, KernelMode, FALSE, NULL);
        (VOID)KeWaitForSingleObject(&ch->ReaderIdle, Executive, KernelMode, FALSE, NULL);
        Hsa2dpCompleteConnects(ch, STATUS_DEVICE_NOT_CONNECTED);
    }

    WdfSpinLockAcquire(Dev->Lock);
    Dev->Playing = FALSE;
    WdfSpinLockRelease(Dev->Lock);
    Hsa2dpPcmFlushReaders(Dev);
    Hsa2dpPostEvent(Dev, Hsa2dpEventRemoved, 0);
}
