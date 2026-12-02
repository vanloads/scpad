/* SPDX-License-Identifier: GPL-3.0-or-later
 *
 * scpadpad: UMDF2 filter on each scpad pad's HID collection (HID\SCPAD_SINPUT_PAD, see scpad.c).
 * It answers the manufacturer, product and serial-number string requests and sends every other
 * request down to the HID class driver unchanged. See docs/DESIGN.md. Written for scpad from the
 * WDF documentation; not derived from Microsoft's samples.
 *
 * Why: VHF answers the HID string requests itself ("Microsoft HID VHF Driver") with no way to set
 * them, and programs such as SDL name a controller after its HID product string.
 */

/* windows.h and ntstatus.h both define STATUS_* codes: take them from ntstatus.h only. */
#define WIN32_NO_STATUS
#include <windows.h>
#undef WIN32_NO_STATUS
#include <ntstatus.h>
#include <initguid.h>
#include <devpkey.h>
#include <wdf.h>
#include <hidclass.h>

#include "scpad_descriptor.h"

/* The conventional USB string indices, for IOCTL_HID_GET_INDEXED_STRING. */
#define STRING_INDEX_MANUFACTURER 1
#define STRING_INDEX_PRODUCT 2
#define STRING_INDEX_SERIAL 3

typedef struct _PAD_CONTEXT {
    WCHAR Serial[18]; /* "xx-xx-xx-xx-xx-xx", or empty when the pad has none of ours */
} PAD_CONTEXT, *PPAD_CONTEXT;
WDF_DECLARE_CONTEXT_TYPE_WITH_NAME(PAD_CONTEXT, PadGetContext)

DRIVER_INITIALIZE DriverEntry;
EVT_WDF_DRIVER_DEVICE_ADD PadEvtDeviceAdd;
EVT_WDF_IO_QUEUE_IO_DEVICE_CONTROL PadEvtIoDeviceControl;

static const WCHAR HexDigits[] = L"0123456789abcdef";

/* The pad's serial is the last 6 bytes of its container id, which scpad.c builds
 * ({5C9AD000-5C9A-4000-80ii-ssssssssssss}). With any other container id, serial-number requests
 * go down like everything else. */
static VOID ReadSerial(WDFDEVICE Device, PPAD_CONTEXT Pad)
{
    WDF_DEVICE_PROPERTY_DATA property;
    DEVPROPTYPE type = DEVPROP_TYPE_EMPTY;
    ULONG needed = 0;
    GUID container;
    ULONG i;

    WDF_DEVICE_PROPERTY_DATA_INIT(&property, &DEVPKEY_Device_ContainerId);
    if (!NT_SUCCESS(WdfDeviceQueryPropertyEx(Device, &property, sizeof(container), &container, &needed,
                                             &type)) ||
        type != DEVPROP_TYPE_GUID || needed != sizeof(container)) {
        return;
    }
    if (container.Data1 != SCPAD_CONTAINER_DATA1 || container.Data2 != SCPAD_CONTAINER_DATA2 ||
        container.Data3 != SCPAD_CONTAINER_DATA3 || container.Data4[0] != SCPAD_CONTAINER_DATA4_0) {
        return;
    }
    for (i = 0; i < 6; i++) {
        Pad->Serial[3 * i] = HexDigits[container.Data4[2 + i] >> 4];
        Pad->Serial[3 * i + 1] = HexDigits[container.Data4[2 + i] & 0xF];
        Pad->Serial[3 * i + 2] = L'-';
    }
    Pad->Serial[17] = L'\0';
}

/* Completes the request with a NUL-terminated string. A buffer that is too small gets as much
 * as fits, still terminated. */
static VOID CompleteString(WDFREQUEST Request, PCWSTR String)
{
    size_t bytes = (wcslen(String) + 1) * sizeof(WCHAR);
    size_t room = 0;
    PWSTR out;
    NTSTATUS status = WdfRequestRetrieveOutputBuffer(Request, sizeof(WCHAR), (PVOID *)&out, &room);

    if (!NT_SUCCESS(status)) {
        WdfRequestComplete(Request, status);
        return;
    }
    room -= room % sizeof(WCHAR);
    if (bytes > room) {
        bytes = room;
    }
    RtlCopyMemory(out, String, bytes);
    out[bytes / sizeof(WCHAR) - 1] = L'\0';
    WdfRequestCompleteWithInformation(Request, STATUS_SUCCESS, bytes);
}

/* Hands the request to the HID class driver below, unchanged, and forgets it. */
static VOID SendDown(WDFQUEUE Queue, WDFREQUEST Request)
{
    WDF_REQUEST_SEND_OPTIONS options;

    WdfRequestFormatRequestUsingCurrentType(Request);
    WDF_REQUEST_SEND_OPTIONS_INIT(&options, WDF_REQUEST_SEND_OPTION_SEND_AND_FORGET);
    if (!WdfRequestSend(Request, WdfDeviceGetIoTarget(WdfIoQueueGetDevice(Queue)), &options)) {
        WdfRequestComplete(Request, WdfRequestGetStatus(Request));
    }
}

VOID PadEvtIoDeviceControl(
    _In_ WDFQUEUE Queue,
    _In_ WDFREQUEST Request,
    _In_ size_t OutputBufferLength,
    _In_ size_t InputBufferLength,
    _In_ ULONG IoControlCode)
{
    PPAD_CONTEXT pad = PadGetContext(WdfIoQueueGetDevice(Queue));
    ULONG index = 0;
    ULONG *in;

    UNREFERENCED_PARAMETER(OutputBufferLength);

    switch (IoControlCode) {
    case IOCTL_HID_GET_MANUFACTURER_STRING:
        index = STRING_INDEX_MANUFACTURER;
        break;
    case IOCTL_HID_GET_PRODUCT_STRING:
        index = STRING_INDEX_PRODUCT;
        break;
    case IOCTL_HID_GET_SERIALNUMBER_STRING:
        index = STRING_INDEX_SERIAL;
        break;
    case IOCTL_HID_GET_INDEXED_STRING:
        if (InputBufferLength >= sizeof(ULONG) &&
            NT_SUCCESS(WdfRequestRetrieveInputBuffer(Request, sizeof(ULONG), (PVOID *)&in, NULL))) {
            index = *in;
        }
        break;
    }

    if (index == STRING_INDEX_MANUFACTURER) {
        CompleteString(Request, SCPAD_MANUFACTURER_W);
    } else if (index == STRING_INDEX_PRODUCT) {
        CompleteString(Request, SCPAD_PRODUCT_W);
    } else if (index == STRING_INDEX_SERIAL && pad->Serial[0] != L'\0') {
        CompleteString(Request, pad->Serial);
    } else {
        SendDown(Queue, Request);
    }
}

NTSTATUS PadEvtDeviceAdd(_In_ WDFDRIVER Driver, _Inout_ PWDFDEVICE_INIT DeviceInit)
{
    WDF_OBJECT_ATTRIBUTES attributes;
    WDF_IO_QUEUE_CONFIG queueConfig;
    WDFDEVICE device;
    NTSTATUS status;

    UNREFERENCED_PARAMETER(Driver);

    /* A filter: requests without a handler here (create, cleanup, close, read, write) go to the
     * HID class driver, which keeps its per-handle state on the file object, and we never own the
     * device's power policy. */
    WdfFdoInitSetFilter(DeviceInit);

    WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&attributes, PAD_CONTEXT);
    status = WdfDeviceCreate(&DeviceInit, &attributes, &device);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    ReadSerial(device, PadGetContext(device));

    /* Parallel, so a slow request below (a pended read through an IOCTL) never holds up another. */
    WDF_IO_QUEUE_CONFIG_INIT_DEFAULT_QUEUE(&queueConfig, WdfIoQueueDispatchParallel);
    queueConfig.PowerManaged = WdfFalse;
    queueConfig.EvtIoDeviceControl = PadEvtIoDeviceControl;
    return WdfIoQueueCreate(device, &queueConfig, WDF_NO_OBJECT_ATTRIBUTES, WDF_NO_HANDLE);
}

NTSTATUS DriverEntry(_In_ PDRIVER_OBJECT DriverObject, _In_ PUNICODE_STRING RegistryPath)
{
    WDF_DRIVER_CONFIG config;
    WDF_DRIVER_CONFIG_INIT(&config, PadEvtDeviceAdd);
    return WdfDriverCreate(DriverObject, RegistryPath, WDF_NO_OBJECT_ATTRIBUTES, &config, WDF_NO_HANDLE);
}
