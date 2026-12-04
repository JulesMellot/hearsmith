/*
 * ACX render endpoint: a 48 kHz 16-bit stereo output whose samples go to
 * the service instead of hardware. The packet clock follows the RT stream
 * engine of the ACX samples (MIT).
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
#include "hsa2dp.h"

/* {8B0E4F61-2C7D-4A55-B1E3-3F9A6C2D7E14} */
DEFINE_GUID(HSA2DP_COMPONENT_GUID, 0x8b0e4f61, 0x2c7d, 0x4a55, 0xb1, 0xe3, 0x3f, 0x9a, 0x6c, 0x2d, 0x7e, 0x14);

DECLARE_CONST_UNICODE_STRING(g_CircuitName, L"HearsmithA2dpRender");

enum { HostPin = 0, BridgePin = 1, PinCount = 2 };

static EVT_ACX_CIRCUIT_CREATE_STREAM Hsa2dpEvtCreateStream;
static EVT_ACX_STREAM_PREPARE_HARDWARE Hsa2dpEvtStreamPrepare;
static EVT_ACX_STREAM_RELEASE_HARDWARE Hsa2dpEvtStreamRelease;
static EVT_ACX_STREAM_RUN Hsa2dpEvtStreamRun;
static EVT_ACX_STREAM_PAUSE Hsa2dpEvtStreamPause;
static EVT_ACX_STREAM_GET_HW_LATENCY Hsa2dpEvtStreamGetHwLatency;
static EVT_ACX_STREAM_ALLOCATE_RTPACKETS Hsa2dpEvtStreamAllocatePackets;
static EVT_ACX_STREAM_FREE_RTPACKETS Hsa2dpEvtStreamFreePackets;
static EVT_ACX_STREAM_SET_RENDER_PACKET Hsa2dpEvtStreamSetRenderPacket;
static EVT_ACX_STREAM_GET_CURRENT_PACKET Hsa2dpEvtStreamGetCurrentPacket;
static EVT_ACX_STREAM_GET_PRESENTATION_POSITION Hsa2dpEvtStreamGetPresentationPosition;
static EVT_WDF_TIMER Hsa2dpEvtStreamTimer;

_IRQL_requires_max_(DISPATCH_LEVEL)
static ULONGLONG Hsa2dpNowHns(_In_ PHSA2DP_STREAM S)
{
    return KSCONVERT_PERFORMANCE_TIME(S->QpcFrequency.QuadPart, KeQueryPerformanceCounter(NULL));
}

_IRQL_requires_max_(DISPATCH_LEVEL)
static VOID Hsa2dpUpdatePosition(_In_ PHSA2DP_STREAM S)
{
    if (S->State != AcxStreamStateRun) {
        return;
    }
    ULONGLONG elapsed = Hsa2dpNowHns(S) - S->StartTime;
    S->Position = S->StartPosition - S->GlitchAdjust + elapsed * HSA2DP_BYTES_PER_SECOND / HNS_PER_SEC;
}

_IRQL_requires_max_(DISPATCH_LEVEL)
static VOID Hsa2dpSchedulePass(_In_ PHSA2DP_STREAM S);

/* One packet's worth of time has passed: hand it to the service. */
_IRQL_requires_max_(DISPATCH_LEVEL)
static VOID Hsa2dpStreamPass(_In_ PHSA2DP_STREAM S)
{
    ULONG current = (ULONG)InterlockedCompareExchange64(&S->CurrentPacket, -1, -1);
    ULONG index = current % S->PacketCount;
    PUCHAR packet = (PUCHAR)S->Packets[index];

    if (index == 0) {
        packet += S->FirstPacketOffset;
    }
    Hsa2dpPcmWrite(S->Owner, packet, S->PacketSize);

    LONG64 completed = InterlockedIncrement64(&S->CurrentPacket) - 1;
    (VOID)AcxRtStreamNotifyPacketComplete(S->Stream, (ULONGLONG)completed, (ULONGLONG)KeQueryPerformanceCounter(NULL).QuadPart);
    Hsa2dpSchedulePass(S);
}

_Use_decl_annotations_
static VOID Hsa2dpSchedulePass(PHSA2DP_STREAM S)
{
    ULONGLONG next = (ULONGLONG)InterlockedCompareExchange64(&S->CurrentPacket, -1, -1) + 1;
    ULONGLONG fromStart = next * S->PacketSize - S->StartPosition;
    ULONGLONG due = S->StartTime + S->GlitchAdjust + fromStart * HNS_PER_SEC / HSA2DP_BYTES_PER_SECOND;
    ULONGLONG now = Hsa2dpNowHns(S);

    if (due > now) {
        /* Negative = relative time. */
        (VOID)WdfTimerStart(S->Timer, -(LONGLONG)(due - now));
        return;
    }
    /* Late (system hiccup): shift the clock instead of bursting. The next
       packet is then due in the future, so this recurses once at most. */
    S->GlitchAdjust += now - due;
    Hsa2dpStreamPass(S);
}

_Use_decl_annotations_
static VOID Hsa2dpEvtStreamTimer(WDFTIMER Timer)
{
    Hsa2dpStreamPass(GetTimerContext(Timer)->Stream);
}

_Use_decl_annotations_
HSA2DP_PAGED
static NTSTATUS Hsa2dpEvtStreamPrepare(ACXSTREAM Stream)
{
    PHSA2DP_STREAM s = GetStreamContext(Stream);
    WDF_TIMER_CONFIG config;
    WDF_OBJECT_ATTRIBUTES attributes;
    NTSTATUS status;

    PAGED_CODE();
    if (s->State == AcxStreamStatePause) {
        return STATUS_SUCCESS;
    }
    if (s->State != AcxStreamStateStop) {
        return STATUS_INVALID_STATE_TRANSITION;
    }
    WDF_TIMER_CONFIG_INIT(&config, Hsa2dpEvtStreamTimer);
    config.AutomaticSerialization = TRUE;
    config.UseHighResolutionTimer = WdfTrue;
    WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&attributes, HSA2DP_TIMER_CONTEXT);
    attributes.ParentObject = Stream;
    status = WdfTimerCreate(&config, &attributes, &s->Timer);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    GetTimerContext(s->Timer)->Stream = s;
    s->State = AcxStreamStatePause;
    return STATUS_SUCCESS;
}

_Use_decl_annotations_
HSA2DP_PAGED
static NTSTATUS Hsa2dpEvtStreamRelease(ACXSTREAM Stream)
{
    PHSA2DP_STREAM s = GetStreamContext(Stream);

    PAGED_CODE();
    if (s->State == AcxStreamStateStop) {
        return STATUS_SUCCESS;
    }
    if (s->Timer != NULL) {
        WdfTimerStop(s->Timer, TRUE);
        WdfObjectDelete(s->Timer);
        s->Timer = NULL;
    }
    KeFlushQueuedDpcs();
    s->Position = 0;
    s->GlitchAdjust = 0;
    InterlockedExchange64(&s->CurrentPacket, 0);
    s->State = AcxStreamStateStop;
    return STATUS_SUCCESS;
}

_IRQL_requires_max_(DISPATCH_LEVEL)
static VOID Hsa2dpSetPlaying(_In_ PHSA2DP_DEVICE Dev, _In_ BOOLEAN Playing)
{
    WdfSpinLockAcquire(Dev->Lock);
    Dev->Playing = Playing;
    if (Playing) {
        /* Start from silence-free, fresh audio. */
        Dev->RingRead = 0;
        Dev->RingFill = 0;
    }
    WdfSpinLockRelease(Dev->Lock);
    if (!Playing) {
        Hsa2dpPcmFlushReaders(Dev);
    }
    Hsa2dpPostEvent(Dev, Playing ? Hsa2dpEventPlaybackStarted : Hsa2dpEventPlaybackStopped, 0);
}

_Use_decl_annotations_
HSA2DP_PAGED
static NTSTATUS Hsa2dpEvtStreamRun(ACXSTREAM Stream)
{
    PHSA2DP_STREAM s = GetStreamContext(Stream);

    PAGED_CODE();
    if (s->State == AcxStreamStateRun) {
        return STATUS_SUCCESS;
    }
    if (s->State != AcxStreamStatePause || s->PacketCount == 0) {
        return STATUS_INVALID_STATE_TRANSITION;
    }
    Hsa2dpSetPlaying(s->Owner, TRUE);
    s->StartTime = Hsa2dpNowHns(s);
    s->StartPosition = s->Position;
    s->GlitchAdjust = 0;
    s->State = AcxStreamStateRun;
    Hsa2dpSchedulePass(s);
    return STATUS_SUCCESS;
}

_Use_decl_annotations_
HSA2DP_PAGED
static NTSTATUS Hsa2dpEvtStreamPause(ACXSTREAM Stream)
{
    PHSA2DP_STREAM s = GetStreamContext(Stream);

    PAGED_CODE();
    if (s->State == AcxStreamStatePause) {
        return STATUS_SUCCESS;
    }
    if (s->State != AcxStreamStateRun) {
        return STATUS_INVALID_STATE_TRANSITION;
    }
    WdfTimerStop(s->Timer, TRUE);
    Hsa2dpUpdatePosition(s);
    s->State = AcxStreamStatePause;
    Hsa2dpSetPlaying(s->Owner, FALSE);
    return STATUS_SUCCESS;
}

_Use_decl_annotations_
HSA2DP_PAGED
static NTSTATUS Hsa2dpEvtStreamGetHwLatency(ACXSTREAM Stream, ULONG* FifoSize, ULONG* Delay)
{
    PHSA2DP_STREAM s = GetStreamContext(Stream);

    PAGED_CODE();
    /* Bytes queued for the service, plus what the headset reports
       (AVDTP delay report, relayed by the service), in 100 ns units. */
    *FifoSize = HSA2DP_PCM_THRESHOLD;
    *Delay = s->Owner->LatencyMs * 10000;
    return STATUS_SUCCESS;
}

_Use_decl_annotations_
HSA2DP_PAGED
static VOID Hsa2dpEvtStreamFreePackets(ACXSTREAM Stream, PACX_RTPACKET Packets, ULONG PacketCount)
{
    PHSA2DP_STREAM s = GetStreamContext(Stream);

    PAGED_CODE();
    for (ULONG i = 0; i < PacketCount; i++) {
        PMDL mdl = Packets[i].RtPacketBuffer.u.MdlType.Mdl;
        if (mdl != NULL) {
            PVOID buffer = MmGetMdlVirtualAddress(mdl);
            IoFreeMdl(mdl);
            ExFreePoolWithTag(buffer, HSA2DP_POOL_TAG);
        }
    }
    ExFreePoolWithTag(Packets, HSA2DP_POOL_TAG);
    for (ULONG i = 0; i < HSA2DP_MAX_RT_PACKETS; i++) {
        s->Packets[i] = NULL;
    }
    s->PacketCount = 0;
}

_Use_decl_annotations_
HSA2DP_PAGED
static NTSTATUS Hsa2dpEvtStreamAllocatePackets(ACXSTREAM Stream, ULONG PacketCount, ULONG PacketSize, PACX_RTPACKET* Packets)
{
    PHSA2DP_STREAM s = GetStreamContext(Stream);
    PACX_RTPACKET packets;
    ULONG allocSize;
    NTSTATUS status;

    PAGED_CODE();
    *Packets = NULL;
    if (PacketCount == 0 || PacketCount > HSA2DP_MAX_RT_PACKETS || PacketSize == 0 ||
        PacketSize > HSA2DP_RING_SIZE / 2) {
        return STATUS_INVALID_PARAMETER;
    }
    status = RtlULongAdd(PacketSize, PAGE_SIZE - 1, &allocSize);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    allocSize = (allocSize / PAGE_SIZE) * PAGE_SIZE;

    packets = (PACX_RTPACKET)ExAllocatePool2(POOL_FLAG_NON_PAGED, sizeof(ACX_RTPACKET) * PacketCount, HSA2DP_POOL_TAG);
    if (packets == NULL) {
        return STATUS_INSUFFICIENT_RESOURCES;
    }
    for (ULONG i = 0; i < PacketCount; i++) {
        ACX_RTPACKET_INIT(&packets[i]);
    }
    for (ULONG i = 0; i < PacketCount; i++) {
        PVOID buffer = ExAllocatePool2(POOL_FLAG_NON_PAGED, allocSize, HSA2DP_POOL_TAG);
        if (buffer == NULL) {
            Hsa2dpEvtStreamFreePackets(Stream, packets, PacketCount);
            return STATUS_INSUFFICIENT_RESOURCES;
        }
        PMDL mdl = IoAllocateMdl(buffer, allocSize, FALSE, FALSE, NULL);
        if (mdl == NULL) {
            ExFreePoolWithTag(buffer, HSA2DP_POOL_TAG);
            Hsa2dpEvtStreamFreePackets(Stream, packets, PacketCount);
            return STATUS_INSUFFICIENT_RESOURCES;
        }
        MmBuildMdlForNonPagedPool(mdl);
        WDF_MEMORY_DESCRIPTOR_INIT_MDL(&packets[i].RtPacketBuffer, mdl, allocSize);
        packets[i].RtPacketSize = PacketSize;
        /* Packet 0 ends on a page boundary so the packets are contiguous
           in the client's mapping. */
        packets[i].RtPacketOffset = i == 0 ? allocSize - PacketSize : 0;
        s->Packets[i] = buffer;
    }
    s->PacketCount = PacketCount;
    s->PacketSize = PacketSize;
    s->FirstPacketOffset = allocSize - PacketSize;
    *Packets = packets;
    return STATUS_SUCCESS;
}

_Use_decl_annotations_
HSA2DP_PAGED
static NTSTATUS Hsa2dpEvtStreamSetRenderPacket(ACXSTREAM Stream, ULONG Packet, ULONG Flags, ULONG EosPacketLength)
{
    PHSA2DP_STREAM s = GetStreamContext(Stream);
    ULONG current = (ULONG)InterlockedCompareExchange64(&s->CurrentPacket, -1, -1);

    UNREFERENCED_PARAMETER(Flags);
    UNREFERENCED_PARAMETER(EosPacketLength);
    PAGED_CODE();
    /* The client is expected to fill the packet we play next. */
    if (Packet <= current) {
        return STATUS_DATA_LATE_ERROR;
    }
    if (Packet > current + 1) {
        return STATUS_DATA_OVERRUN;
    }
    return STATUS_SUCCESS;
}

_Use_decl_annotations_
HSA2DP_PAGED
static NTSTATUS Hsa2dpEvtStreamGetCurrentPacket(ACXSTREAM Stream, PULONG CurrentPacket)
{
    PHSA2DP_STREAM s = GetStreamContext(Stream);

    PAGED_CODE();
    *CurrentPacket = (ULONG)InterlockedCompareExchange64(&s->CurrentPacket, -1, -1);
    return STATUS_SUCCESS;
}

_Use_decl_annotations_
HSA2DP_PAGED
static NTSTATUS Hsa2dpEvtStreamGetPresentationPosition(ACXSTREAM Stream, PULONGLONG PositionInBlocks, PULONGLONG QPCPosition)
{
    PHSA2DP_STREAM s = GetStreamContext(Stream);

    PAGED_CODE();
    Hsa2dpUpdatePosition(s);
    *PositionInBlocks = s->Position / HSA2DP_BYTES_PER_FRAME;
    *QPCPosition = (ULONGLONG)KeQueryPerformanceCounter(NULL).QuadPart;
    return STATUS_SUCCESS;
}

_Use_decl_annotations_
HSA2DP_PAGED
static NTSTATUS Hsa2dpEvtCreateStream(
    WDFDEVICE Device,
    ACXCIRCUIT Circuit,
    ACXPIN Pin,
    PACXSTREAM_INIT StreamInit,
    ACXDATAFORMAT StreamFormat,
    const GUID* SignalProcessingMode,
    ACXOBJECTBAG VarArguments)
{
    ACX_STREAM_CALLBACKS streamCallbacks;
    ACX_RT_STREAM_CALLBACKS rtCallbacks;
    WDF_OBJECT_ATTRIBUTES attributes;
    ACXSTREAM stream;
    PHSA2DP_STREAM s;
    NTSTATUS status;

    UNREFERENCED_PARAMETER(Pin);
    UNREFERENCED_PARAMETER(SignalProcessingMode);
    UNREFERENCED_PARAMETER(VarArguments);
    PAGED_CODE();

    /* Only the one format we advertise. */
    if (AcxDataFormatGetSampleRate(StreamFormat) != HSA2DP_SAMPLE_RATE ||
        AcxDataFormatGetChannelsCount(StreamFormat) != HSA2DP_CHANNELS ||
        AcxDataFormatGetBlockAlign(StreamFormat) != HSA2DP_BYTES_PER_FRAME) {
        return STATUS_NO_MATCH;
    }

    ACX_STREAM_CALLBACKS_INIT(&streamCallbacks);
    streamCallbacks.EvtAcxStreamPrepareHardware = Hsa2dpEvtStreamPrepare;
    streamCallbacks.EvtAcxStreamReleaseHardware = Hsa2dpEvtStreamRelease;
    streamCallbacks.EvtAcxStreamRun = Hsa2dpEvtStreamRun;
    streamCallbacks.EvtAcxStreamPause = Hsa2dpEvtStreamPause;
    status = AcxStreamInitAssignAcxStreamCallbacks(StreamInit, &streamCallbacks);
    if (!NT_SUCCESS(status)) {
        return status;
    }

    ACX_RT_STREAM_CALLBACKS_INIT(&rtCallbacks);
    rtCallbacks.EvtAcxStreamGetHwLatency = Hsa2dpEvtStreamGetHwLatency;
    rtCallbacks.EvtAcxStreamAllocateRtPackets = Hsa2dpEvtStreamAllocatePackets;
    rtCallbacks.EvtAcxStreamFreeRtPackets = Hsa2dpEvtStreamFreePackets;
    rtCallbacks.EvtAcxStreamSetRenderPacket = Hsa2dpEvtStreamSetRenderPacket;
    rtCallbacks.EvtAcxStreamGetCurrentPacket = Hsa2dpEvtStreamGetCurrentPacket;
    rtCallbacks.EvtAcxStreamGetPresentationPosition = Hsa2dpEvtStreamGetPresentationPosition;
    status = AcxStreamInitAssignAcxRtStreamCallbacks(StreamInit, &rtCallbacks);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    AcxStreamInitSetAcxRtStreamSupportsNotifications(StreamInit);

    WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&attributes, HSA2DP_STREAM);
    status = AcxRtStreamCreate(Device, Circuit, &attributes, &StreamInit, &stream);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    s = GetStreamContext(stream);
    RtlZeroMemory(s, sizeof(*s));
    s->Owner = GetDeviceContext(Device);
    s->Stream = stream;
    s->State = AcxStreamStateStop;
    KeQueryPerformanceCounter(&s->QpcFrequency);
    return STATUS_SUCCESS;
}

_IRQL_requires_(PASSIVE_LEVEL)
static NTSTATUS Hsa2dpAddFormat(_In_ WDFDEVICE Device, _In_ ACXCIRCUIT Circuit, _In_ ACXPIN Pin)
{
    KSDATAFORMAT_WAVEFORMATEXTENSIBLE wave;
    ACX_DATAFORMAT_CONFIG config;
    WDF_OBJECT_ATTRIBUTES attributes;
    ACXDATAFORMAT format;
    ACXDATAFORMATLIST list;
    NTSTATUS status;

    RtlZeroMemory(&wave, sizeof(wave));
    wave.DataFormat.FormatSize = sizeof(wave);
    wave.DataFormat.MajorFormat = KSDATAFORMAT_TYPE_AUDIO;
    wave.DataFormat.SubFormat = KSDATAFORMAT_SUBTYPE_PCM;
    wave.DataFormat.Specifier = KSDATAFORMAT_SPECIFIER_WAVEFORMATEX;
    wave.WaveFormatExt.Format.wFormatTag = WAVE_FORMAT_EXTENSIBLE;
    wave.WaveFormatExt.Format.nChannels = HSA2DP_CHANNELS;
    wave.WaveFormatExt.Format.nSamplesPerSec = HSA2DP_SAMPLE_RATE;
    wave.WaveFormatExt.Format.nAvgBytesPerSec = HSA2DP_BYTES_PER_SECOND;
    wave.WaveFormatExt.Format.nBlockAlign = HSA2DP_BYTES_PER_FRAME;
    wave.WaveFormatExt.Format.wBitsPerSample = 16;
    wave.WaveFormatExt.Format.cbSize = sizeof(WAVEFORMATEXTENSIBLE) - sizeof(WAVEFORMATEX);
    wave.WaveFormatExt.Samples.wValidBitsPerSample = 16;
    wave.WaveFormatExt.dwChannelMask = KSAUDIO_SPEAKER_STEREO;
    wave.WaveFormatExt.SubFormat = KSDATAFORMAT_SUBTYPE_PCM;

    ACX_DATAFORMAT_CONFIG_INIT_KS(&config, &wave);
    WDF_OBJECT_ATTRIBUTES_INIT(&attributes);
    attributes.ParentObject = Circuit;
    status = AcxDataFormatCreate(Device, &attributes, &config, &format);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    list = AcxPinGetRawDataFormatList(Pin);
    if (list == NULL) {
        return STATUS_INSUFFICIENT_RESOURCES;
    }
    return AcxDataFormatListAddDataFormat(list, format);
}

_Use_decl_annotations_
HSA2DP_PAGED
NTSTATUS Hsa2dpAudioCreateCircuit(PHSA2DP_DEVICE Dev)
{
    PACXCIRCUIT_INIT init;
    WDF_OBJECT_ATTRIBUTES attributes;
    ACX_PIN_CONFIG pinConfig;
    ACXCIRCUIT circuit;
    ACXPIN pins[PinCount];
    NTSTATUS status;

    PAGED_CODE();

    init = AcxCircuitInitAllocate(Dev->Device);
    if (init == NULL) {
        return STATUS_INSUFFICIENT_RESOURCES;
    }
    AcxCircuitInitSetComponentId(init, &HSA2DP_COMPONENT_GUID);
    status = AcxCircuitInitAssignName(init, &g_CircuitName);
    if (NT_SUCCESS(status)) {
        AcxCircuitInitSetCircuitType(init, AcxCircuitTypeRender);
        status = AcxCircuitInitAssignAcxCreateStreamCallback(init, Hsa2dpEvtCreateStream);
    }
    if (!NT_SUCCESS(status)) {
        AcxCircuitInitFree(init);
        return status;
    }
    WDF_OBJECT_ATTRIBUTES_INIT(&attributes);
    status = AcxCircuitCreate(Dev->Device, &attributes, &init, &circuit);
    if (!NT_SUCCESS(status)) {
        if (init != NULL) {
            AcxCircuitInitFree(init);
        }
        return status;
    }

    /* Host pin: what Windows plays into. */
    ACX_PIN_CONFIG_INIT(&pinConfig);
    pinConfig.Type = AcxPinTypeSink;
    pinConfig.Communication = AcxPinCommunicationSink;
    pinConfig.Category = &KSCATEGORY_AUDIO;
    WDF_OBJECT_ATTRIBUTES_INIT(&attributes);
    attributes.ParentObject = circuit;
    status = AcxPinCreate(circuit, &attributes, &pinConfig, &pins[HostPin]);
    if (!NT_SUCCESS(status)) {
        return status;
    }

    /* Bridge pin: the headphones. */
    ACX_PIN_CONFIG_INIT(&pinConfig);
    pinConfig.Type = AcxPinTypeSource;
    pinConfig.Communication = AcxPinCommunicationNone;
    pinConfig.Category = &KSNODETYPE_HEADPHONES;
    WDF_OBJECT_ATTRIBUTES_INIT(&attributes);
    attributes.ParentObject = circuit;
    status = AcxPinCreate(circuit, &attributes, &pinConfig, &pins[BridgePin]);
    if (!NT_SUCCESS(status)) {
        return status;
    }

    status = Hsa2dpAddFormat(Dev->Device, circuit, pins[HostPin]);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    status = AcxCircuitAddPins(circuit, pins, PinCount);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    Dev->Render = circuit;
    return STATUS_SUCCESS;
}
