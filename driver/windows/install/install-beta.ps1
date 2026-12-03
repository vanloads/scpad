# SPDX-License-Identifier: GPL-3.0-or-later
# Install the scpad driver for BETA testing. Run from an Administrator PowerShell, in the package
# folder build.ps1 makes (or pass -Package):
#   powershell -ExecutionPolicy Bypass -File install-beta.ps1
#
# 1. Copies the package (and uninstall.ps1) to %ProgramData%\scpad, which only administrators can change.
# 2. Makes a code-signing certificate on this PC, signs scpad.cat and scpadpad.cat with it, DELETES its
#    private key and checks that the key is gone. Only then is the certificate trusted (Root +
#    TrustedPublisher, this PC only). If the key can't be deleted, it stops and trusts nothing.
# 3. Creates the Root\scpad device and installs the scpad driver on it.
# 4. Adds the scpadpad driver, which Windows puts on each pad when it appears.
# 5. Plugs in a test pad for a moment, so Windows binds scpadpad before any app sees a pad.
# Undo everything with uninstall.ps1. Released builds will be signed through SignPath instead.
param([string]$Package = $PSScriptRoot)
$ErrorActionPreference = 'Stop'
$HardwareId = 'Root\scpad'

$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $admin) { throw 'Run this from an Administrator PowerShell.' }
if ($env:PROCESSOR_ARCHITECTURE -ne 'AMD64') { throw "The scpad driver is for 64-bit x64 Windows only (this is $env:PROCESSOR_ARCHITECTURE). Nothing was changed." }
if ([Environment]::OSVersion.Version.Build -lt 19041) { throw 'The scpad driver needs Windows 10 version 2004 or later. Nothing was changed.' }
$files = 'scpad.dll', 'scpad.inf', 'scpad.cat', 'scpadpad.dll', 'scpadpad.inf', 'scpadpad.cat' | ForEach-Object { Join-Path $Package $_ }
foreach ($f in $files) {
    if (-not (Test-Path $f)) { throw "Missing $f. Run the copy of this script in the package folder build.ps1 makes." }
}

# 1. Stage the package where only administrators can change it: the signature below vouches for these
#    copies. The folder is made new each time, so nothing left there by another program is used.
$root = Join-Path $env:ProgramData 'scpad'
$dest = Join-Path $root 'driver'
if ([IO.Path]::GetFullPath($Package).StartsWith($root, [StringComparison]::OrdinalIgnoreCase)) { throw "Run this from the package folder, not from $root." }
$old = Get-Item $root -Force -ErrorAction SilentlyContinue
if ($old) {
    if ($old.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "$root is a link to another folder. Remove it first." }
    Remove-Item $root -Recurse -Force
}
New-Item -ItemType Directory $root | Out-Null
icacls $root /inheritance:r /grant:r '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' '*S-1-5-32-545:(OI)(CI)RX' | Out-Null
if ($LASTEXITCODE) { throw "Could not protect $root (icacls exit code $LASTEXITCODE)." }
New-Item -ItemType Directory $dest | Out-Null
Copy-Item $files $dest
$uninstall = Join-Path $Package 'uninstall.ps1'
if (Test-Path $uninstall) { Copy-Item $uninstall $root }

# 2. Per-PC certificate: sign, delete the private key, check it is gone, and only then trust it.
$subject = 'CN=scpad beta driver (this PC only)'
$cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject $subject `
    -CertStoreLocation Cert:\LocalMachine\My -KeyExportPolicy NonExportable -NotAfter (Get-Date).AddYears(5)
$thumb = $cert.Thumbprint
$public = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2 (, $cert.Export('Cert'))
$rsa = [System.Security.Cryptography.X509Certificates.RSACertificateExtensions]::GetRSAPrivateKey($cert)
$keyName = $rsa.Key.KeyName; $keyProvider = $rsa.Key.Provider
$rsa.Dispose()
try {
    foreach ($cat in 'scpad.cat', 'scpadpad.cat') {
        $sig = Set-AuthenticodeSignature -FilePath (Join-Path $dest $cat) -Certificate $cert -HashAlgorithm SHA256
        if ($sig.Status -notin 'Valid', 'UnknownError') { throw "Signing $cat failed: $($sig.StatusMessage)" }
    }
} finally {
    Remove-Item "Cert:\LocalMachine\My\$thumb" -DeleteKey -ErrorAction SilentlyContinue
}
if (-not $keyName -or (Test-Path "Cert:\LocalMachine\My\$thumb") -or
    [System.Security.Cryptography.CngKey]::Exists($keyName, $keyProvider, [System.Security.Cryptography.CngKeyOpenOptions]::MachineKey)) {
    throw "The certificate's private key could not be deleted, so the certificate was NOT trusted and the driver was NOT installed. Look for '$subject' in certlm.msc > Personal and delete it."
}
foreach ($storeName in 'Root', 'TrustedPublisher') {
    $store = New-Object System.Security.Cryptography.X509Certificates.X509Store $storeName, 'LocalMachine'
    $store.Open('ReadWrite'); $store.Add($public); $store.Close()
}
Write-Host "Signed scpad.cat and scpadpad.cat with a certificate trusted on this PC only (thumbprint $thumb). Its private key is deleted (checked)."

# 3. Create the root device and install the driver on it (what devcon install does; Windows has
#    no inbox command for it).
Add-Type -Language CSharp -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
public static class ScpadSetup {
    [StructLayout(LayoutKind.Sequential)] struct SP_DEVINFO_DATA { public int cbSize; public Guid ClassGuid; public int DevInst; public IntPtr Reserved; }
    [DllImport("setupapi.dll", SetLastError = true)] static extern IntPtr SetupDiCreateDeviceInfoList(ref Guid cls, IntPtr hwnd);
    [DllImport("setupapi.dll", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool SetupDiCreateDeviceInfoW(IntPtr set, string name, ref Guid cls, string desc, IntPtr hwnd, int flags, ref SP_DEVINFO_DATA data);
    [DllImport("setupapi.dll", SetLastError = true)] static extern bool SetupDiSetDeviceRegistryPropertyW(IntPtr set, ref SP_DEVINFO_DATA data, int prop, byte[] buf, int size);
    [DllImport("setupapi.dll", SetLastError = true)] static extern bool SetupDiCallClassInstaller(int fn, IntPtr set, ref SP_DEVINFO_DATA data);
    [DllImport("setupapi.dll", SetLastError = true)] static extern bool SetupDiDestroyDeviceInfoList(IntPtr set);
    [DllImport("newdev.dll", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool UpdateDriverForPlugAndPlayDevicesW(IntPtr hwnd, string hwid, string inf, int flags, out bool reboot);
    const int DICD_GENERATE_ID = 1, SPDRP_HARDWAREID = 1, DIF_REGISTERDEVICE = 0x19, INSTALLFLAG_FORCE = 1;

    public static void CreateRootDevice(string hwid) {
        Guid cls = new Guid("4d36e97d-e325-11ce-bfc1-08002be10318"); // System class
        IntPtr set = SetupDiCreateDeviceInfoList(ref cls, IntPtr.Zero);
        if (set == new IntPtr(-1)) throw new Win32Exception();
        try {
            var data = new SP_DEVINFO_DATA { cbSize = Marshal.SizeOf(typeof(SP_DEVINFO_DATA)) };
            if (!SetupDiCreateDeviceInfoW(set, "System", ref cls, null, IntPtr.Zero, DICD_GENERATE_ID, ref data)) throw new Win32Exception();
            byte[] ids = System.Text.Encoding.Unicode.GetBytes(hwid + "\0\0");
            if (!SetupDiSetDeviceRegistryPropertyW(set, ref data, SPDRP_HARDWAREID, ids, ids.Length)) throw new Win32Exception();
            if (!SetupDiCallClassInstaller(DIF_REGISTERDEVICE, set, ref data)) throw new Win32Exception();
        } finally { SetupDiDestroyDeviceInfoList(set); }
    }

    public static bool InstallDriver(string hwid, string inf) {
        bool reboot;
        if (!UpdateDriverForPlugAndPlayDevicesW(IntPtr.Zero, hwid, inf, INSTALLFLAG_FORCE, out reboot)) throw new Win32Exception();
        return reboot;
    }

    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)] static extern Microsoft.Win32.SafeHandles.SafeFileHandle CreateFileW(string name, uint access, uint share, IntPtr sa, uint disposition, uint flags, IntPtr template);
    [DllImport("kernel32.dll", SetLastError = true)] static extern bool DeviceIoControl(Microsoft.Win32.SafeHandles.SafeFileHandle h, uint code, byte[] inBuf, int inLen, IntPtr outBuf, int outLen, out int returned, IntPtr overlapped);
    const uint IOCTL_CREATE_PAD = 0x0022E004; // crates/scpad-proto/src/control.rs

    // Plugs in one pad on pid.codes' test id (1209:0001) and returns its handle; closing the handle
    // unplugs it. CREATE_PAD: size, protocol 2, index, output 0 (SInput), serial, 2 reserved, VID, PID.
    public static Microsoft.Win32.SafeHandles.SafeFileHandle PlugTestPad() {
        var h = CreateFileW(@"\\.\ScpadControl", 0xC0000000, 3, IntPtr.Zero, 3, 0, IntPtr.Zero);
        if (h.IsInvalid) throw new Win32Exception();
        byte[] req = { 20, 0, 0, 0, 2, 0, 15, 0, 0x02, (byte)'W', (byte)'A', (byte)'R', (byte)'M', 0, 0, 0, 0x09, 0x12, 0x01, 0x00 };
        int n;
        if (!DeviceIoControl(h, IOCTL_CREATE_PAD, req, req.Length, IntPtr.Zero, 0, out n, IntPtr.Zero)) { var e = new Win32Exception(); h.Dispose(); throw e; }
        return h;
    }
}
'@
if (-not (Get-PnpDevice -Class System -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains $HardwareId })) {
    [ScpadSetup]::CreateRootDevice($HardwareId)
    Write-Host 'Created the Root\scpad device.'
}
$reboot = [ScpadSetup]::InstallDriver($HardwareId, (Join-Path $dest 'scpad.inf'))

# 4. The pad driver. There is no device to create: Windows installs it on each pad when it appears.
pnputil /add-driver (Join-Path $dest 'scpadpad.inf') /install | Out-Host
if ($LASTEXITCODE -notin 0, 259, 3010) { throw "pnputil could not add scpadpad.inf (exit code $LASTEXITCODE)" }
if ($LASTEXITCODE -eq 3010) { $reboot = $true }

# The driver just installed uses the new certificate: stop trusting the ones earlier installs left.
foreach ($storeName in 'Root', 'TrustedPublisher') {
    Get-ChildItem "Cert:\LocalMachine\$storeName" | Where-Object { $_.Subject -eq $subject -and $_.Thumbprint -ne $thumb } | ForEach-Object {
        Remove-Item $_.PSPath
        Write-Host "Removed an earlier scpad certificate ($($_.Thumbprint)) from $storeName."
    }
}

# The name joy.cpl shows, for both USB ids a pad may use.
foreach ($id in 'VID_2E8A&PID_10C6', 'VID_1209&PID_0001') {
    $oem = "HKLM:\SYSTEM\CurrentControlSet\Control\MediaProperties\PrivateProperties\Joystick\OEM\$id"
    New-Item -Path $oem -Force | Out-Null
    Set-ItemProperty -Path $oem -Name OEMName -Value 'Virtual Steam Controller'
    # A per-user copy wins over it; drop a stale one (an older build's name) so Windows rereads it.
    Remove-Item -Path "HKCU:\System\CurrentControlSet\Control\MediaProperties\PrivateProperties\Joystick\OEM\$id" -Recurse -ErrorAction SilentlyContinue
}

# 5. Plug in one test pad now, so Windows binds scpadpad to the pad id here and not in front of an
#    app. The first pad on a PC otherwise shows the generic "HID VHF Driver" name for a few seconds,
#    and Steam keeps the name it first sees. The test id (1209:0001) keeps that window away from
#    the id real pads use (2E8A:10C6).
if (-not $reboot) {
    try {
        $pad = [ScpadSetup]::PlugTestPad()
        try {
            $named = $false
            for ($i = 0; $i -lt 120 -and -not $named; $i++) {
                Start-Sleep -Milliseconds 500
                $named = [bool](Get-PnpDevice -PresentOnly -Class HIDClass -ErrorAction SilentlyContinue | Where-Object {
                        $_.HardwareID -contains 'HID\SCPAD_SINPUT_PAD' -and $_.FriendlyName -eq 'Virtual Steam Controller' })
            }
            if ($named) { Write-Host 'Pad driver ready: a test pad came up as "Virtual Steam Controller".' }
            else { Write-Warning 'A test pad did not get its name within 60 seconds; check-pad.ps1 shows why.' }
        } finally { $pad.Dispose() }
    } catch {
        Write-Warning "Could not plug in a test pad ($($_.Exception.Message)). The first pad may show a generic name for a few seconds."
    }
}

Start-Sleep -Seconds 2
Get-PnpDevice -Class System | Where-Object FriendlyName -like '*scpad*' | Format-Table -AutoSize Status, FriendlyName, InstanceId
if ($reboot) { Write-Warning 'Windows asks for a restart to finish installing.' }
Write-Host "scpad beta driver installed. To remove it, run $root\uninstall.ps1 as administrator."
if ($reboot) { exit 3010 }
exit 0
