/*
 * Driver entry, PnP device add and hardware callbacks.
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
#include "hsa2dp.h"

_Use_decl_annotations_
HSA2DP_INIT
NTSTATUS DriverEntry(PDRIVER_OBJECT DriverObject, PUNICODE_STRING RegistryPath)
{
    WDF_DRIVER_CONFIG config;
    ACX_DRIVER_CONFIG acxConfig;
    WDFDRIVER driver;
    NTSTATUS status;

    /* Non-executable non-paged pool everywhere. */
    ExInitializeDriverRuntime(DrvRtPoolNxOptIn);

    WDF_DRIVER_CONFIG_INIT(&config, Hsa2dpEvtDeviceAdd);
    status = WdfDriverCreate(DriverObject, RegistryPath, WDF_NO_OBJECT_ATTRIBUTES, &config, &driver);
    if (!NT_SUCCESS(status)) {
        return status;
    }

    ACX_DRIVER_CONFIG_INIT(&acxConfig);
    return AcxDriverInitialize(driver, &acxConfig);
}

_Use_decl_annotations_
HSA2DP_PAGED
NTSTATUS Hsa2dpEvtDeviceAdd(WDFDRIVER Driver, PWDFDEVICE_INIT DeviceInit)
{
    NTSTATUS status;
    WDF_OBJECT_ATTRIBUTES attributes;
    WDF_PNPPOWER_EVENT_CALLBACKS pnp;
    WDF_DEVICE_PNP_CAPABILITIES caps;
    ACX_DEVICEINIT_CONFIG acxInit;
    ACX_DEVICE_CONFIG acxConfig;
    WDFDEVICE device;
    PHSA2DP_DEVICE dev;

    PAGED_CODE();

    ACX_DEVICEINIT_CONFIG_INIT(&acxInit);
    status = AcxDeviceInitInitialize(DeviceInit, &acxInit);
    if (!NT_SUCCESS(status)) {
        return status;
    }

    WDF_PNPPOWER_EVENT_CALLBACKS_INIT(&pnp);
    pnp.EvtDevicePrepareHardware = Hsa2dpEvtPrepareHardware;
    pnp.EvtDeviceReleaseHardware = Hsa2dpEvtReleaseHardware;
    WdfDeviceInitSetPnpPowerEventCallbacks(DeviceInit, &pnp);

    WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&attributes, HSA2DP_DEVICE);
    attributes.EvtCleanupCallback = Hsa2dpEvtDeviceCleanup;
    status = WdfDeviceCreate(&DeviceInit, &attributes, &device);
    if (!NT_SUCCESS(status)) {
        return status;
    }

    dev = GetDeviceContext(device);
    RtlZeroMemory(dev, sizeof(*dev));
    dev->Device = device;
    dev->IoTarget = WdfDeviceGetIoTarget(device);
    for (ULONG i = 0; i < 2; i++) {
        dev->Channels[i].Owner = dev;
        dev->Channels[i].Index = i;
        dev->Channels[i].State = ChannelClosed;
        KeInitializeEvent(&dev->Channels[i].Idle, NotificationEvent, TRUE);
        KeInitializeEvent(&dev->Channels[i].ReaderIdle, NotificationEvent, TRUE);
    }

    WDF_OBJECT_ATTRIBUTES_INIT(&attributes);
    attributes.ParentObject = device;
    status = WdfSpinLockCreate(&attributes, &dev->Lock);
    if (!NT_SUCCESS(status)) {
        return status;
    }

    dev->Ring = (PUCHAR)ExAllocatePool2(POOL_FLAG_NON_PAGED, HSA2DP_RING_SIZE, HSA2DP_POOL_TAG);
    if (dev->Ring == NULL) {
        return STATUS_INSUFFICIENT_RESOURCES;
    }

    ACX_DEVICE_CONFIG_INIT(&acxConfig);
    status = AcxDeviceInitialize(device, &acxConfig);
    if (!NT_SUCCESS(status)) {
        return status;
    }

    WDF_DEVICE_PNP_CAPABILITIES_INIT(&caps);
    caps.SurpriseRemovalOK = WdfTrue;
    WdfDeviceSetPnpCapabilities(device, &caps);

    /* Lets the service learn about arrivals without polling. */
    status = WdfDeviceCreateDeviceInterface(device, &GUID_DEVINTERFACE_HEARSMITH_A2DP, NULL);
    if (!NT_SUCCESS(status)) {
        return status;
    }

    status = Hsa2dpAudioCreateCircuit(dev);
    if (!NT_SUCCESS(status)) {
        return status;
    }

    return Hsa2dpControlAttach(Driver, dev);
}

_Use_decl_annotations_
HSA2DP_PAGED
NTSTATUS Hsa2dpEvtPrepareHardware(WDFDEVICE Device, WDFCMRESLIST Resources, WDFCMRESLIST ResourcesTranslated)
{
    PHSA2DP_DEVICE dev = GetDeviceContext(Device);
    NTSTATUS status;

    UNREFERENCED_PARAMETER(Resources);
    UNREFERENCED_PARAMETER(ResourcesTranslated);
    PAGED_CODE();

    status = Hsa2dpBthStart(dev);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    return AcxDeviceAddCircuit(Device, dev->Render);
}

_Use_decl_annotations_
HSA2DP_PAGED
NTSTATUS Hsa2dpEvtReleaseHardware(WDFDEVICE Device, WDFCMRESLIST ResourcesTranslated)
{
    PHSA2DP_DEVICE dev = GetDeviceContext(Device);

    UNREFERENCED_PARAMETER(ResourcesTranslated);
    PAGED_CODE();

    (VOID)AcxDeviceRemoveCircuit(Device, dev->Render);
    Hsa2dpBthStop(dev);
    return STATUS_SUCCESS;
}

_Use_decl_annotations_
VOID Hsa2dpEvtDeviceCleanup(WDFOBJECT Object)
{
    PHSA2DP_DEVICE dev = GetDeviceContext((WDFDEVICE)Object);

    Hsa2dpControlDetach(dev);
    if (dev->Ring != NULL) {
        ExFreePoolWithTag(dev->Ring, HSA2DP_POOL_TAG);
        dev->Ring = NULL;
    }
}
