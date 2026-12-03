/* SPDX-License-Identifier: GPL-3.0-or-later
 *
 * scpad: UMDF2 driver that hosts virtual Steam Controllers on the Virtual HID Framework (VHF).
 * See docs/DESIGN.md. Written for scpad; not derived from Microsoft's vhidmini2 sample.
 *
 * - One root-enumerated device (Root\scpad) exposes \\.\ScpadControl.
 * - Each open handle may create one pad (CREATE_PAD): a VHF child with the fixed descriptor from
 *   scpad_descriptor.h. Nothing descriptor-like is ever accepted from user mode.
 * - SUBMIT hands one input report to VHF. Output reports the host writes are queued per pad and
 *   returned by GET_OUTPUT, which pends until one arrives.
 * - Closing the handle (including when the process dies) deletes the pad: hot-unplug.
 * - Opt-in XInput mode: a pad created with SCPAD_OUTPUT_XINPUT gets no VHF child. It takes a
 *   slot on the XUSB bus this device exposes (GUID_DEVINTERFACE_XUSB, enabled only while such a
 *   pad exists), and XInput's own IOCTLs read it. See crates/scpad-proto/src/xinput.rs.
 */

/* windows.h and ntstatus.h both define STATUS_* codes: take them from ntstatus.h only. */
#define WIN32_NO_STATUS
#include <windows.h>
#undef WIN32_NO_STATUS
#include <ntstatus.h>
#include <wdf.h>
#include <vhf.h>

#include "scpad_descriptor.h"

#define RING_LEN 8

/* One XInput-mode pad, as XInput sees it. */
typedef struct _XUSB_SLOT {
    struct _FILE_CONTEXT *PadFile; /* NULL: empty, and XInput reads "not connected" */
    ULONG Packet;                /* bumped on every SUBMIT so games see a new state */
    UCHAR Gamepad[SCPAD_XUSB_GAMEPAD_SIZE];
    UCHAR Led;                   /* XInput stores its user index here and reads it back */
    USHORT VendorId;
    USHORT ProductId;
} XUSB_SLOT;

typedef struct _DEVICE_CONTEXT {
    WDFQUEUE OutputQueue; /* manual queue: pended GET_OUTPUT requests */
    LONG PadCount;
    /* Guards Slots, XusbPads and every FILE_CONTEXT's XusbSlot. Lock order: XusbLock, then a
     * file's Lock. */
    WDFWAITLOCK XusbLock;
    XUSB_SLOT Slots[SCPAD_XUSB_SLOTS];
    ULONG XusbPads;
    /* Serials of the live VHF pads. SerialLock is a leaf lock: taken last, never held over a call. */
    WDFWAITLOCK SerialLock;
    BOOLEAN SerialUsed[SCPAD_MAX_PADS];
    UCHAR Serials[SCPAD_MAX_PADS][6];
} DEVICE_CONTEXT, *PDEVICE_CONTEXT;
WDF_DECLARE_CONTEXT_TYPE_WITH_NAME(DEVICE_CONTEXT, DeviceGetContext)

typedef struct _FILE_CONTEXT {
    PDEVICE_CONTEXT Device;
    WDFFILEOBJECT FileObject;
    WDFIOTARGET VhfTarget; /* our own stack, opened by file: VHF's UMDF entry point */
    WDFWAITLOCK Lock;      /* guards everything below */
    VHFHANDLE Vhf;         /* set exactly while this handle's pad counts in PadCount */
    UCHAR XusbSlot;        /* XInput-mode pad: its slot + 1, else 0 (set with both locks held) */
    UCHAR SerialSlot;      /* this VHF pad's entry in Serials + 1, else 0 */
    BOOLEAN Closing;
    ULONG RingHead;
    ULONG RingCount;
    UCHAR Ring[RING_LEN][SCPAD_OUTPUT_REPORT_SIZE];
    WCHAR InstanceId[19]; /* "scpad_" + 12 hex digits + NUL */
    VHF_CONFIG Config;    /* kept for the pad's lifetime, as the known-good WinUHid driver does */
} FILE_CONTEXT, *PFILE_CONTEXT;
WDF_DECLARE_CONTEXT_TYPE_WITH_NAME(FILE_CONTEXT, FileGetContext)

DRIVER_INITIALIZE DriverEntry;
EVT_WDF_DRIVER_DEVICE_ADD ScpadEvtDeviceAdd;
EVT_WDF_DEVICE_FILE_CREATE ScpadEvtFileCreate;
EVT_WDF_FILE_CLEANUP ScpadEvtFileCleanup;
EVT_WDF_FILE_CLOSE ScpadEvtFileClose;
EVT_WDF_IO_QUEUE_IO_DEVICE_CONTROL ScpadEvtIoDeviceControl;
EVT_VHF_ASYNC_OPERATION ScpadEvtVhfWriteReport;

static const WCHAR HexDigits[] = L"0123456789abcdef";
static const GUID XusbInterfaceGuid = SCPAD_XUSB_GUID_INIT;

/* The pad's hardware ids (MULTI_SZ). VHF makes the first one the device id, which Plug and Play
 * accepts only as ENUMERATOR\NAME with exactly one backslash (else System log event 56). hidclass
 * turns it into the HID collection's id HID\SCPAD_SINPUT_PAD, which scpadpad.inf matches. VHF's
 * own id stays second, so Windows still installs the inbox HID stack (hidvhf.inf) on the pad. */
static const WCHAR PadHardwareIds[] = L"VHF\\" SCPAD_PAD_HWID_W L"\0HID_DEVICE_SYSTEM_VHF\0";

/* ---------- output reports (host -> pad) ---------- */

/* Called with Lock held. When the ring is full the oldest report is dropped: for rumble the
 * newest command is the one that matters. */
static VOID RingPush(PFILE_CONTEXT f, const UCHAR *Report)
{
    if (f->RingCount == RING_LEN) {
        f->RingHead = (f->RingHead + 1) % RING_LEN;
        f->RingCount--;
    }
    RtlCopyMemory(f->Ring[(f->RingHead + f->RingCount) % RING_LEN], Report, SCPAD_OUTPUT_REPORT_SIZE);
    f->RingCount++;
}

static VOID CompleteOutput(WDFREQUEST Request, const UCHAR *Report)
{
    PVOID out;
    NTSTATUS status = WdfRequestRetrieveOutputBuffer(Request, SCPAD_OUTPUT_REPORT_SIZE, &out, NULL);
    if (!NT_SUCCESS(status)) {
        WdfRequestComplete(Request, status);
        return;
    }
    RtlCopyMemory(out, Report, SCPAD_OUTPUT_REPORT_SIZE);
    WdfRequestCompleteWithInformation(Request, STATUS_SUCCESS, SCPAD_OUTPUT_REPORT_SIZE);
}

/* Hands one output report to the pad's app: a waiting GET_OUTPUT takes it directly (requests
 * only wait while the ring is empty); otherwise it is queued. */
static NTSTATUS DeliverOutput(PFILE_CONTEXT f, const UCHAR *Report)
{
    WDFREQUEST waiting = NULL;
    NTSTATUS status = STATUS_SUCCESS;

    WdfWaitLockAcquire(f->Lock, NULL);
    if (f->Closing) {
        status = STATUS_DEVICE_REMOVED;
    } else if (!NT_SUCCESS(WdfIoQueueRetrieveRequestByFileObject(f->Device->OutputQueue, f->FileObject,
                                                                  &waiting))) {
        waiting = NULL;
        RingPush(f, Report);
    }
    WdfWaitLockRelease(f->Lock);

    if (waiting != NULL) {
        CompleteOutput(waiting, Report);
    }
    return status;
}

/* VHF: the host wrote an output report (WriteFile / HidD_SetOutputReport). */
VOID ScpadEvtVhfWriteReport(
    _In_ PVOID VhfClientContext,
    _In_ VHFOPERATIONHANDLE VhfOperationHandle,
    _In_opt_ PVOID VhfOperationContext,
    _In_ PHID_XFER_PACKET Packet)
{
    PFILE_CONTEXT f = (PFILE_CONTEXT)VhfClientContext;
    UCHAR report[SCPAD_OUTPUT_REPORT_SIZE] = {0};
    ULONG skip;

    UNREFERENCED_PARAMETER(VhfOperationContext);

    if (Packet == NULL || Packet->reportBuffer == NULL || Packet->reportBufferLen == 0) {
        VhfAsyncOperationComplete(VhfOperationHandle, STATUS_INVALID_PARAMETER);
        return;
    }
    /* Normalise to "report id first", whether or not the buffer already starts with it. */
    report[0] = Packet->reportId;
    skip = (Packet->reportBuffer[0] == Packet->reportId) ? 0 : 1;
    RtlCopyMemory(report + skip, Packet->reportBuffer, min(Packet->reportBufferLen, sizeof(report) - skip));
    VhfAsyncOperationComplete(VhfOperationHandle, DeliverOutput(f, report));
}

/* ---------- IOCTLs ---------- */

static NTSTATUS GetInfo(WDFREQUEST Request, size_t *Written)
{
    SCPAD_INFO *info;
    size_t len = 0;
    NTSTATUS status = WdfRequestRetrieveOutputBuffer(Request, SCPAD_INFO_BASE_SIZE, (PVOID *)&info, &len);
    if (NT_SUCCESS(status)) {
        /* Clients from before Features ask with 12 bytes and want Size == 12 exactly. */
        info->Size = (len >= sizeof(*info)) ? sizeof(*info) : SCPAD_INFO_BASE_SIZE;
        info->ProtocolVersion = SCPAD_PROTOCOL_VERSION;
        info->MaxPads = SCPAD_MAX_PADS;
        info->DescriptorCrc32 = SCPAD_DESCRIPTOR_CRC32;
        if (info->Size == sizeof(*info)) {
            info->Features = SCPAD_FEATURE_XINPUT;
        }
        *Written = info->Size;
    }
    return status;
}

/* ---------- XInput mode: the XUSB bus ---------- */

static VOID Put16(UCHAR *At, USHORT V)
{
    RtlCopyMemory(At, &V, sizeof(V));
}

static VOID SetXusbInterface(PDEVICE_CONTEXT d, BOOLEAN On)
{
    WdfDeviceSetDeviceInterfaceStateEx((WDFDEVICE)WdfObjectContextGetObject(d), &XusbInterfaceGuid, NULL, On);
}

static NTSTATUS CreateXusbPad(PFILE_CONTEXT f, const SCPAD_CREATE_PAD *req)
{
    PDEVICE_CONTEXT d = f->Device;
    NTSTATUS status = STATUS_INSUFFICIENT_RESOURCES;
    ULONG i;

    WdfWaitLockAcquire(d->XusbLock, NULL);
    WdfWaitLockAcquire(f->Lock, NULL);
    if (f->Vhf != NULL || f->XusbSlot != 0 || f->Closing) {
        status = STATUS_INVALID_DEVICE_STATE;
    } else if (InterlockedIncrement(&d->PadCount) > SCPAD_MAX_PADS) {
        InterlockedDecrement(&d->PadCount);
    } else {
        for (i = 0; i < SCPAD_XUSB_SLOTS && d->Slots[i].PadFile != NULL; i++) {
        }
        if (i == SCPAD_XUSB_SLOTS) {
            InterlockedDecrement(&d->PadCount);
        } else {
            RtlZeroMemory(&d->Slots[i], sizeof(d->Slots[i]));
            d->Slots[i].PadFile = f;
            d->Slots[i].Packet = 1;
            d->Slots[i].VendorId = req->VendorId;
            d->Slots[i].ProductId = req->ProductId;
            f->XusbSlot = (UCHAR)(i + 1);
            status = STATUS_SUCCESS;
        }
    }
    WdfWaitLockRelease(f->Lock);
    /* The interface exists only while XInput-mode pads do, so XInput never sees scpad otherwise. */
    if (NT_SUCCESS(status) && ++d->XusbPads == 1) {
        SetXusbInterface(d, TRUE);
    }
    WdfWaitLockRelease(d->XusbLock);
    return status;
}

static NTSTATUS SubmitXusb(PFILE_CONTEXT f, WDFREQUEST Request)
{
    PDEVICE_CONTEXT d = f->Device;
    PUCHAR gamepad;
    NTSTATUS status = WdfRequestRetrieveInputBuffer(Request, SCPAD_XUSB_GAMEPAD_SIZE, (PVOID *)&gamepad, NULL);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    WdfWaitLockAcquire(d->XusbLock, NULL);
    if (f->XusbSlot == 0) {
        status = STATUS_INVALID_DEVICE_STATE;
    } else {
        XUSB_SLOT *s = &d->Slots[f->XusbSlot - 1];
        RtlCopyMemory(s->Gamepad, gamepad, SCPAD_XUSB_GAMEPAD_SIZE);
        s->Packet++;
    }
    WdfWaitLockRelease(d->XusbLock);
    return status;
}

/* Called from ScpadEvtFileClose. */
static VOID RemoveXusbPad(PFILE_CONTEXT f)
{
    PDEVICE_CONTEXT d = f->Device;

    WdfWaitLockAcquire(d->XusbLock, NULL);
    if (f->XusbSlot != 0) {
        d->Slots[f->XusbSlot - 1].PadFile = NULL;
        f->XusbSlot = 0;
        InterlockedDecrement(&d->PadCount);
        if (--d->XusbPads == 0) {
            SetXusbInterface(d, FALSE);
        }
    }
    WdfWaitLockRelease(d->XusbLock);
}

/* GET_INFORMATION (no input) -> 12 bytes: version u16, slot count, connected count, two flag
 * words (XInput skips the bus if bit 0x80 of either is set; ours are 0), VID, PID. XInput then
 * asks GET_GAMEPAD_STATE for every slot below the slot count. */
static NTSTATUS XusbGetInformation(PDEVICE_CONTEXT d, WDFREQUEST Request, size_t *Written)
{
    PUCHAR out;
    USHORT vid = SCPAD_ALLOWED_IDS[0][0], pid = SCPAD_ALLOWED_IDS[0][1];
    UCHAR connected = 0;
    ULONG i;
    NTSTATUS status = WdfRequestRetrieveOutputBuffer(Request, 12, (PVOID *)&out, NULL);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    WdfWaitLockAcquire(d->XusbLock, NULL);
    for (i = SCPAD_XUSB_SLOTS; i-- > 0;) {
        if (d->Slots[i].PadFile != NULL) {
            connected++;
            vid = d->Slots[i].VendorId; /* ends on the lowest used slot; always one of our ids */
            pid = d->Slots[i].ProductId;
        }
    }
    WdfWaitLockRelease(d->XusbLock);
    RtlZeroMemory(out, 12);
    Put16(out, SCPAD_XUSB_VERSION);
    out[2] = SCPAD_XUSB_SLOTS;
    out[3] = connected;
    Put16(out + 8, vid);
    Put16(out + 10, pid);
    *Written = 12;
    return STATUS_SUCCESS;
}

/* GET_GAMEPAD_STATE. Version 0x0101 asks with { version u16, slot } and gets 29 bytes:
 * version, status (1 = connected), 2 unknown, packet u32, 2 unknown, XINPUT_GAMEPAD, 6 unknown.
 * Version 0x0100 asks with { slot } and gets 20 bytes: status, unknown, headset id (0xFF: none),
 * packet u32, unknown, XINPUT_GAMEPAD. */
static NTSTATUS XusbGetState(PDEVICE_CONTEXT d, WDFREQUEST Request, size_t InLen, size_t *Written)
{
    PUCHAR in = NULL, out = NULL;
    BOOLEAN v0101 = InLen >= 3;
    size_t size = v0101 ? 29 : 20;
    UCHAR slot;
    XUSB_SLOT s;
    NTSTATUS status = WdfRequestRetrieveInputBuffer(Request, 1, (PVOID *)&in, NULL);
    if (NT_SUCCESS(status)) {
        status = WdfRequestRetrieveOutputBuffer(Request, size, (PVOID *)&out, NULL);
    }
    if (!NT_SUCCESS(status)) {
        return status;
    }
    slot = v0101 ? in[2] : in[0];
    if (slot >= SCPAD_XUSB_SLOTS) {
        return STATUS_INVALID_PARAMETER;
    }
    WdfWaitLockAcquire(d->XusbLock, NULL);
    s = d->Slots[slot];
    WdfWaitLockRelease(d->XusbLock);

    RtlZeroMemory(out, size);
    if (v0101) {
        Put16(out, SCPAD_XUSB_VERSION);
        out[2] = s.PadFile != NULL;
        RtlCopyMemory(out + 5, &s.Packet, 4);
        RtlCopyMemory(out + 11, s.Gamepad, SCPAD_XUSB_GAMEPAD_SIZE);
    } else {
        out[0] = s.PadFile != NULL;
        out[2] = 0xFF;
        RtlCopyMemory(out + 3, &s.Packet, 4);
        RtlCopyMemory(out + 8, s.Gamepad, SCPAD_XUSB_GAMEPAD_SIZE);
    }
    *Written = size;
    return STATUS_SUCCESS;
}

/* GET_CAPABILITIES { version u16, slot } -> 24 bytes: version, type, subtype, supported buttons
 * u16, trigger and stick resolutions, 6 unknown, motors. */
static NTSTATUS XusbGetCapabilities(PDEVICE_CONTEXT d, WDFREQUEST Request, size_t *Written)
{
    PUCHAR in = NULL, out = NULL;
    BOOLEAN connected;
    ULONG i;
    NTSTATUS status = WdfRequestRetrieveInputBuffer(Request, 3, (PVOID *)&in, NULL);
    if (NT_SUCCESS(status)) {
        status = WdfRequestRetrieveOutputBuffer(Request, 24, (PVOID *)&out, NULL);
    }
    if (!NT_SUCCESS(status)) {
        return status;
    }
    if (in[2] >= SCPAD_XUSB_SLOTS) {
        return STATUS_INVALID_PARAMETER;
    }
    WdfWaitLockAcquire(d->XusbLock, NULL);
    connected = d->Slots[in[2]].PadFile != NULL;
    WdfWaitLockRelease(d->XusbLock);
    if (!connected) {
        return STATUS_DEVICE_NOT_CONNECTED;
    }
    RtlZeroMemory(out, 24);
    Put16(out, SCPAD_XUSB_VERSION);
    out[2] = 1;             /* XINPUT_DEVTYPE_GAMEPAD */
    out[3] = 1;             /* XINPUT_DEVSUBTYPE_GAMEPAD */
    Put16(out + 4, 0xF7FF); /* every XINPUT_GAMEPAD_* button, guide included */
    out[6] = 0xFF;
    out[7] = 0xFF;
    for (i = 0; i < 4; i++) {
        Put16(out + 8 + 2 * i, 0xFFC0); /* stick resolution, as wired pads report it */
    }
    out[22] = 0xFF;
    out[23] = 0xFF;
    *Written = 24;
    return STATUS_SUCCESS;
}

/* GET_LED_STATE { version u16, slot } -> { version u16, led }. */
static NTSTATUS XusbGetLed(PDEVICE_CONTEXT d, WDFREQUEST Request, size_t *Written)
{
    PUCHAR in = NULL, out = NULL;
    NTSTATUS status = WdfRequestRetrieveInputBuffer(Request, 3, (PVOID *)&in, NULL);
    if (NT_SUCCESS(status)) {
        status = WdfRequestRetrieveOutputBuffer(Request, 3, (PVOID *)&out, NULL);
    }
    if (!NT_SUCCESS(status)) {
        return status;
    }
    if (in[2] >= SCPAD_XUSB_SLOTS) {
        return STATUS_INVALID_PARAMETER;
    }
    Put16(out, SCPAD_XUSB_VERSION);
    WdfWaitLockAcquire(d->XusbLock, NULL);
    out[2] = d->Slots[in[2]].Led;
    WdfWaitLockRelease(d->XusbLock);
    *Written = 3;
    return STATUS_SUCCESS;
}

/* SET_GAMEPAD_STATE { slot, led, left motor, right motor, flags: 1 = led, 2 = motors }. Rumble
 * goes to the pad's app as an SInput rumble command, the same thing an SInput pad gets. */
static NTSTATUS XusbSetState(PDEVICE_CONTEXT d, WDFREQUEST Request)
{
    PUCHAR in;
    UCHAR report[SCPAD_OUTPUT_REPORT_SIZE] = {0};
    XUSB_SLOT *s;
    NTSTATUS status = WdfRequestRetrieveInputBuffer(Request, 5, (PVOID *)&in, NULL);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    if (in[0] >= SCPAD_XUSB_SLOTS) {
        return STATUS_INVALID_PARAMETER;
    }
    WdfWaitLockAcquire(d->XusbLock, NULL);
    s = &d->Slots[in[0]];
    if (s->PadFile == NULL) {
        status = STATUS_DEVICE_NOT_CONNECTED;
    } else {
        if (in[4] & 1) {
            s->Led = in[1];
        }
        if (in[4] & 2) {
            report[0] = SCPAD_SINPUT_OUTPUT_ID;
            report[1] = SCPAD_SINPUT_CMD_HAPTIC;
            report[2] = SCPAD_SINPUT_HAPTIC_RUMBLE;
            report[3] = in[2];
            report[5] = in[3];
            DeliverOutput(s->PadFile, report); /* its file can't close while we hold XusbLock */
        }
    }
    WdfWaitLockRelease(d->XusbLock);
    return status;
}

/* A pad's instance id is made from its serial, and Plug and Play must never see two devices with
 * the same one, so a serial that is in use is refused. Called with f->Lock held. */
static NTSTATUS ClaimSerial(PFILE_CONTEXT f, const UCHAR *Serial)
{
    PDEVICE_CONTEXT d = f->Device;
    NTSTATUS status = STATUS_INSUFFICIENT_RESOURCES;
    ULONG i, free = SCPAD_MAX_PADS;

    WdfWaitLockAcquire(d->SerialLock, NULL);
    for (i = 0; i < SCPAD_MAX_PADS; i++) {
        if (!d->SerialUsed[i]) {
            free = i;
        } else if (RtlCompareMemory(d->Serials[i], Serial, 6) == 6) {
            status = STATUS_OBJECT_NAME_COLLISION;
            break;
        }
    }
    if (i == SCPAD_MAX_PADS && free != SCPAD_MAX_PADS) {
        d->SerialUsed[free] = TRUE;
        RtlCopyMemory(d->Serials[free], Serial, 6);
        f->SerialSlot = (UCHAR)(free + 1);
        status = STATUS_SUCCESS;
    }
    WdfWaitLockRelease(d->SerialLock);
    return status;
}

/* After the pad's VHF device is gone (or was never made). */
static VOID ReleaseSerial(PFILE_CONTEXT f)
{
    WdfWaitLockAcquire(f->Device->SerialLock, NULL);
    if (f->SerialSlot != 0) {
        f->Device->SerialUsed[f->SerialSlot - 1] = FALSE;
        f->SerialSlot = 0;
    }
    WdfWaitLockRelease(f->Device->SerialLock);
}

static NTSTATUS CreatePad(PFILE_CONTEXT f, WDFREQUEST Request)
{
    SCPAD_CREATE_PAD *req;
    PVHF_CONFIG config = &f->Config;
    VHFHANDLE vhf = NULL;
    NTSTATUS status;
    ULONG i;

    status = WdfRequestRetrieveInputBuffer(Request, sizeof(*req), (PVOID *)&req, NULL);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    if (req->Size != sizeof(*req) || req->ProtocolVersion != SCPAD_PROTOCOL_VERSION) {
        return STATUS_REVISION_MISMATCH;
    }
    /* Only the USB ids scpad may present, never any other vendor's. */
    for (i = 0; i < SCPAD_ALLOWED_ID_COUNT; i++) {
        if (req->VendorId == SCPAD_ALLOWED_IDS[i][0] && req->ProductId == SCPAD_ALLOWED_IDS[i][1]) {
            break;
        }
    }
    if (i == SCPAD_ALLOWED_ID_COUNT) {
        return STATUS_INVALID_PARAMETER;
    }
    if (req->Output == SCPAD_OUTPUT_XINPUT) {
        return CreateXusbPad(f, req);
    }
    if (req->Output != SCPAD_OUTPUT_SINPUT) {
        return STATUS_INVALID_PARAMETER;
    }

    WdfWaitLockAcquire(f->Lock, NULL);
    if (f->Vhf != NULL || f->XusbSlot != 0 || f->Closing) {
        WdfWaitLockRelease(f->Lock);
        return STATUS_INVALID_DEVICE_STATE;
    }
    if (InterlockedIncrement(&f->Device->PadCount) > SCPAD_MAX_PADS) {
        InterlockedDecrement(&f->Device->PadCount);
        WdfWaitLockRelease(f->Lock);
        return STATUS_INSUFFICIENT_RESOURCES;
    }
    status = ClaimSerial(f, req->Serial);
    if (!NT_SUCCESS(status)) {
        InterlockedDecrement(&f->Device->PadCount);
        WdfWaitLockRelease(f->Lock);
        return status;
    }

    /* Stable identity per controller, so Windows keeps per-device settings: instance id
     * "scpad_<serial hex>", and a container id whose last 6 bytes are the serial (scpadpad.c
     * reads the pad's serial back from it). */
    RtlCopyMemory(f->InstanceId, L"scpad_", 6 * sizeof(WCHAR));
    for (i = 0; i < 6; i++) {
        f->InstanceId[6 + 2 * i] = HexDigits[req->Serial[i] >> 4];
        f->InstanceId[7 + 2 * i] = HexDigits[req->Serial[i] & 0xF];
    }
    f->InstanceId[18] = L'\0';

    VHF_CONFIG_INIT(config, WdfIoTargetWdmGetTargetFileHandle(f->VhfTarget),
                    (USHORT)sizeof(SCPAD_REPORT_DESCRIPTOR), (PUCHAR)SCPAD_REPORT_DESCRIPTOR);
    config->VhfClientContext = f;
    config->VendorID = req->VendorId;
    config->ProductID = req->ProductId;
    config->VersionNumber = SCPAD_DEVICE_VERSION;
    /* Both lengths count every terminator, so VHF never reads past either buffer. */
    config->InstanceID = f->InstanceId;
    config->InstanceIDLength = (USHORT)sizeof(f->InstanceId);
    config->HardwareIDs = (PWSTR)PadHardwareIds;
    config->HardwareIDsLength = (USHORT)sizeof(PadHardwareIds);
    config->ContainerID.Data1 = SCPAD_CONTAINER_DATA1;
    config->ContainerID.Data2 = SCPAD_CONTAINER_DATA2;
    config->ContainerID.Data3 = SCPAD_CONTAINER_DATA3;
    config->ContainerID.Data4[0] = SCPAD_CONTAINER_DATA4_0;
    config->ContainerID.Data4[1] = req->Index;
    RtlCopyMemory(&config->ContainerID.Data4[2], req->Serial, 6);
    /* No feature or get-input-report callbacks: the descriptor has no feature reports, VHF fails
     * those requests itself, and it buffers input reports. */
    config->EvtVhfAsyncOperationWriteReport = ScpadEvtVhfWriteReport;

    status = VhfCreate(config, &vhf);
    if (NT_SUCCESS(status)) {
        status = VhfStart(vhf);
        if (!NT_SUCCESS(status)) {
            VhfDelete(vhf, TRUE);
        }
    }
    if (NT_SUCCESS(status)) {
        f->Vhf = vhf;
    } else {
        ReleaseSerial(f);
        InterlockedDecrement(&f->Device->PadCount);
    }
    WdfWaitLockRelease(f->Lock);
    return status;
}

static NTSTATUS Submit(PFILE_CONTEXT f, WDFREQUEST Request, size_t InLen)
{
    HID_XFER_PACKET packet;
    NTSTATUS status;

    if (InLen == SCPAD_XUSB_GAMEPAD_SIZE) {
        return SubmitXusb(f, Request);
    }
    if (InLen != SCPAD_INPUT_REPORT_SIZE) {
        return STATUS_INVALID_BUFFER_SIZE;
    }
    status = WdfRequestRetrieveInputBuffer(Request, SCPAD_INPUT_REPORT_SIZE, (PVOID *)&packet.reportBuffer, NULL);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    packet.reportBufferLen = SCPAD_INPUT_REPORT_SIZE;
    packet.reportId = packet.reportBuffer[0];
    if (packet.reportId != 0x01 && packet.reportId != 0x02) { /* the descriptor's input reports */
        return STATUS_INVALID_PARAMETER;
    }

    WdfWaitLockAcquire(f->Lock, NULL);
    status = (f->Vhf == NULL) ? STATUS_INVALID_DEVICE_STATE : VhfReadReportSubmit(f->Vhf, &packet);
    WdfWaitLockRelease(f->Lock);
    return status;
}

/* Completes the request itself, now or when a report arrives. */
static VOID GetOutput(PFILE_CONTEXT f, WDFREQUEST Request, size_t OutLen)
{
    UCHAR report[SCPAD_OUTPUT_REPORT_SIZE];
    NTSTATUS status = STATUS_SUCCESS;

    if (OutLen < SCPAD_OUTPUT_REPORT_SIZE) {
        WdfRequestComplete(Request, STATUS_BUFFER_TOO_SMALL);
        return;
    }
    WdfWaitLockAcquire(f->Lock, NULL);
    if ((f->Vhf == NULL && f->XusbSlot == 0) || f->Closing) {
        status = STATUS_INVALID_DEVICE_STATE;
    } else if (f->RingCount > 0) {
        RtlCopyMemory(report, f->Ring[f->RingHead], SCPAD_OUTPUT_REPORT_SIZE);
        f->RingHead = (f->RingHead + 1) % RING_LEN;
        f->RingCount--;
    } else {
        /* Forwarded under the lock, so a report arriving now finds this request. */
        status = WdfRequestForwardToIoQueue(Request, f->Device->OutputQueue);
        if (NT_SUCCESS(status)) {
            WdfWaitLockRelease(f->Lock);
            return;
        }
    }
    WdfWaitLockRelease(f->Lock);

    if (NT_SUCCESS(status)) {
        CompleteOutput(Request, report);
    } else {
        WdfRequestComplete(Request, status);
    }
}

VOID ScpadEvtIoDeviceControl(
    _In_ WDFQUEUE Queue,
    _In_ WDFREQUEST Request,
    _In_ size_t OutputBufferLength,
    _In_ size_t InputBufferLength,
    _In_ ULONG IoControlCode)
{
    PFILE_CONTEXT f = FileGetContext(WdfRequestGetFileObject(Request));
    size_t written = 0;
    NTSTATUS status;

    UNREFERENCED_PARAMETER(Queue);

    switch (IoControlCode) {
    case SCPAD_IOCTL_GET_INFO:
        status = GetInfo(Request, &written);
        break;
    case SCPAD_IOCTL_CREATE_PAD:
        status = CreatePad(f, Request);
        break;
    case SCPAD_IOCTL_SUBMIT:
        status = Submit(f, Request, InputBufferLength);
        break;
    case SCPAD_IOCTL_GET_OUTPUT:
        GetOutput(f, Request, OutputBufferLength);
        return;
    case SCPAD_IOCTL_XUSB_GET_INFORMATION:
        status = XusbGetInformation(f->Device, Request, &written);
        break;
    case SCPAD_IOCTL_XUSB_GET_CAPABILITIES:
        status = XusbGetCapabilities(f->Device, Request, &written);
        break;
    case SCPAD_IOCTL_XUSB_GET_LED_STATE:
        status = XusbGetLed(f->Device, Request, &written);
        break;
    case SCPAD_IOCTL_XUSB_GET_GAMEPAD_STATE:
        status = XusbGetState(f->Device, Request, InputBufferLength, &written);
        break;
    case SCPAD_IOCTL_XUSB_SET_GAMEPAD_STATE:
        status = XusbSetState(f->Device, Request);
        break;
    case SCPAD_IOCTL_XUSB_POWER_DOWN:
        status = STATUS_SUCCESS; /* a virtual pad has nothing to switch off */
        break;
    default:
        status = STATUS_INVALID_DEVICE_REQUEST;
        break;
    }
    WdfRequestCompleteWithInformation(Request, status, written);
}

/* ---------- file objects: one per open handle ---------- */

VOID ScpadEvtFileCreate(_In_ WDFDEVICE Device, _In_ WDFREQUEST Request, _In_ WDFFILEOBJECT FileObject)
{
    PFILE_CONTEXT f = FileGetContext(FileObject); /* zeroed by the framework */
    WDF_OBJECT_ATTRIBUTES attributes;
    WDF_IO_TARGET_OPEN_PARAMS open;
    NTSTATUS status;

    f->Device = DeviceGetContext(Device);
    f->FileObject = FileObject;

    WDF_OBJECT_ATTRIBUTES_INIT(&attributes);
    attributes.ParentObject = FileObject;
    status = WdfWaitLockCreate(&attributes, &f->Lock);
    if (NT_SUCCESS(status)) {
        status = WdfIoTargetCreate(Device, &attributes, &f->VhfTarget);
    }
    if (NT_SUCCESS(status)) {
        /* VHF in UMDF takes a file handle on our own device stack. */
        WDF_IO_TARGET_OPEN_PARAMS_INIT_OPEN_BY_FILE(&open, NULL);
        status = WdfIoTargetOpen(f->VhfTarget, &open);
    }
    WdfRequestComplete(Request, status);
}

/* Last handle closed (or the process died): refuse new work and cancel waiting GET_OUTPUTs.
 * The pad itself is deleted in ScpadEvtFileClose, after all I/O on the file has finished
 * (the same split the known-good WinUHid driver uses). */
VOID ScpadEvtFileCleanup(_In_ WDFFILEOBJECT FileObject)
{
    PFILE_CONTEXT f = FileGetContext(FileObject);
    WDFREQUEST waiting;

    if (f->Lock == NULL) {
        return; /* create failed early */
    }
    WdfWaitLockAcquire(f->Lock, NULL);
    f->Closing = TRUE;
    WdfWaitLockRelease(f->Lock);

    while (NT_SUCCESS(WdfIoQueueRetrieveRequestByFileObject(f->Device->OutputQueue, FileObject, &waiting))) {
        WdfRequestComplete(waiting, STATUS_CANCELLED);
    }
}

/* All I/O on the file is done: unplug the pad. */
VOID ScpadEvtFileClose(_In_ WDFFILEOBJECT FileObject)
{
    PFILE_CONTEXT f = FileGetContext(FileObject);
    VHFHANDLE vhf;

    if (f->Lock == NULL) {
        return;
    }
    WdfWaitLockAcquire(f->Lock, NULL);
    f->Closing = TRUE;
    vhf = f->Vhf;
    f->Vhf = NULL;
    WdfWaitLockRelease(f->Lock);

    if (vhf != NULL) {
        VhfDelete(vhf, TRUE); /* waits for in-flight VHF callbacks */
        ReleaseSerial(f);
        InterlockedDecrement(&f->Device->PadCount);
    }
    RemoveXusbPad(f);
    if (f->VhfTarget != NULL) {
        WdfObjectDelete(f->VhfTarget);
        f->VhfTarget = NULL;
    }
}

/* ---------- device and driver ---------- */

NTSTATUS ScpadEvtDeviceAdd(_In_ WDFDRIVER Driver, _Inout_ PWDFDEVICE_INIT DeviceInit)
{
    WDF_OBJECT_ATTRIBUTES attributes;
    WDF_FILEOBJECT_CONFIG fileConfig;
    WDF_IO_QUEUE_CONFIG queueConfig;
    WDFDEVICE device;
    NTSTATUS status;
    DECLARE_CONST_UNICODE_STRING(link, L"\\DosDevices\\Global\\" SCPAD_DEVICE_NAME);

    UNREFERENCED_PARAMETER(Driver);

    /* The INF installs VHF below this driver, so we are a filter on that stack that handles our
     * own control requests. */
    WdfFdoInitSetFilter(DeviceInit);

    WDF_FILEOBJECT_CONFIG_INIT(&fileConfig, ScpadEvtFileCreate, ScpadEvtFileClose, ScpadEvtFileCleanup);
    fileConfig.AutoForwardCleanupClose = WdfFalse;
    WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&attributes, FILE_CONTEXT);
    attributes.SynchronizationScope = WdfSynchronizationScopeNone;
    WdfDeviceInitSetFileObjectConfig(DeviceInit, &fileConfig, &attributes);

    WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&attributes, DEVICE_CONTEXT);
    status = WdfDeviceCreate(&DeviceInit, &attributes, &device);
    if (!NT_SUCCESS(status)) {
        return status;
    }

    WDF_OBJECT_ATTRIBUTES_INIT(&attributes);
    attributes.ParentObject = device;
    status = WdfWaitLockCreate(&attributes, &DeviceGetContext(device)->XusbLock);
    if (NT_SUCCESS(status)) {
        status = WdfWaitLockCreate(&attributes, &DeviceGetContext(device)->SerialLock);
    }
    if (NT_SUCCESS(status)) {
        status = WdfDeviceCreateDeviceInterface(device, &XusbInterfaceGuid, NULL);
    }
    if (!NT_SUCCESS(status)) {
        return status;
    }
    /* Off until the first XInput-mode pad (FALSE here stops the automatic enable at start). */
    WdfDeviceSetDeviceInterfaceStateEx(device, &XusbInterfaceGuid, NULL, FALSE);

    WDF_IO_QUEUE_CONFIG_INIT_DEFAULT_QUEUE(&queueConfig, WdfIoQueueDispatchParallel);
    queueConfig.PowerManaged = WdfFalse;
    queueConfig.EvtIoDeviceControl = ScpadEvtIoDeviceControl;
    status = WdfIoQueueCreate(device, &queueConfig, WDF_NO_OBJECT_ATTRIBUTES, WDF_NO_HANDLE);
    if (NT_SUCCESS(status)) {
        WDF_IO_QUEUE_CONFIG_INIT(&queueConfig, WdfIoQueueDispatchManual);
        queueConfig.PowerManaged = WdfFalse;
        status = WdfIoQueueCreate(device, &queueConfig, WDF_NO_OBJECT_ATTRIBUTES,
                                  &DeviceGetContext(device)->OutputQueue);
    }
    return NT_SUCCESS(status) ? WdfDeviceCreateSymbolicLink(device, &link) : status;
}

NTSTATUS DriverEntry(_In_ PDRIVER_OBJECT DriverObject, _In_ PUNICODE_STRING RegistryPath)
{
    WDF_DRIVER_CONFIG config;
    WDF_DRIVER_CONFIG_INIT(&config, ScpadEvtDeviceAdd);
    return WdfDriverCreate(DriverObject, RegistryPath, WDF_NO_OBJECT_ATTRIBUTES, &config, WDF_NO_HANDLE);
}
