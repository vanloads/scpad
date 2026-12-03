# SPDX-License-Identifier: GPL-3.0-or-later
# Install the scpad driver for BETA testing. Run from an Administrator PowerShell, in the package
# folder build.ps1 makes (or pass -Package):
#   powershell -ExecutionPolicy Bypass -File install-beta.ps1
#
# 1. Copies the package (and uninstall.ps1) to %ProgramData%\scpad, which only administrators can change.
# 2. Makes a code-signing certificate on this PC, signs scpad.cat with it, DELETES its
#    private key and checks that the key is gone. Only then is the certificate trusted (Root +
#    TrustedPublisher, this PC only). If the key can't be deleted, it stops and trusts nothing.
# 3. Creates the Root\scpad device and installs the scpad driver on it.
# 4. Removes scpadpad, the second driver that earlier betas had (it named the pads, and Windows kept
#    reporting it as crashed).
# 5. Maps the pad for Windows.Gaming.Input and GameInput (registry), so games that read controllers
#    through them (Unity's default, for one) see an Xbox-style gamepad.
# Undo everything with uninstall.ps1. Released builds will be signed through SignPath instead.
param([string]$Package = $PSScriptRoot)
$ErrorActionPreference = 'Stop'
$HardwareId = 'Root\scpad'

$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $admin) { throw 'Run this from an Administrator PowerShell.' }
if ($env:PROCESSOR_ARCHITECTURE -ne 'AMD64') { throw "The scpad driver is for 64-bit x64 Windows only (this is $env:PROCESSOR_ARCHITECTURE). Nothing was changed." }
if ([Environment]::OSVersion.Version.Build -lt 19041) { throw 'The scpad driver needs Windows 10 version 2004 or later. Nothing was changed.' }
$files = 'scpad.dll', 'scpad.inf', 'scpad.cat' | ForEach-Object { Join-Path $Package $_ }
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
    $sig = Set-AuthenticodeSignature -FilePath (Join-Path $dest 'scpad.cat') -Certificate $cert -HashAlgorithm SHA256
    if ($sig.Status -notin 'Valid', 'UnknownError') { throw "Signing scpad.cat failed: $($sig.StatusMessage)" }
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
Write-Host "Signed scpad.cat with a certificate trusted on this PC only (thumbprint $thumb). Its private key is deleted (checked)."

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
}
'@
if (-not (Get-PnpDevice -Class System -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains $HardwareId })) {
    [ScpadSetup]::CreateRootDevice($HardwareId)
    Write-Host 'Created the Root\scpad device.'
}
$reboot = [ScpadSetup]::InstallDriver($HardwareId, (Join-Path $dest 'scpad.inf'))

# 4. Earlier betas also installed scpadpad on each pad. Windows picks it again for every new pad as long
#    as its package is here, so remove the package (its oemN.inf copy has catalog scpadpad.cat).
Get-ChildItem (Join-Path $env:windir 'INF\oem*.inf') -ErrorAction SilentlyContinue |
    Where-Object { Select-String -Path $_.FullName -Pattern '^\s*CatalogFile\s*=\s*scpadpad\.cat\s*$' -Quiet } |
    ForEach-Object {
        pnputil /delete-driver $_.Name /uninstall /force | Out-Host
        if ($LASTEXITCODE -notin 0, 3010) { throw "pnputil could not remove the old scpadpad driver $($_.Name) (exit code $LASTEXITCODE)" }
        if ($LASTEXITCODE -eq 3010) { $reboot = $true }
        Write-Host 'Removed the scpadpad driver of an earlier beta.'
    }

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

# Windows.Gaming.Input and GameInput: map the SInput pad to an Xbox-style Gamepad (and UI
# navigation), so WGI/GameInput games and engines (Unity's default backend, Chromium, gilrs) see a
# gamepad and not only a raw controller. The key is per VID/PID, so it applies to every device on
# SInput's shared id 2E8A:10C6; the indices are those of SInput's reference descriptor, which ours
# matches in every button and axis (crates/scpad-proto/src/descriptor.rs): buttons are SInput bits,
# axes 0 LX, 1 LY, 2 RX, 3 LT, 4 RT, 5 RY, Y down-positive. A device INF can't own this key
# (infverif: "not isolated to HKR"), so it lives here and uninstall.ps1 removes it. A key someone
# else wrote is left alone.
$gameInputKey = 'HKLM:\SYSTEM\CurrentControlSet\Control\GameInput\Devices\2E8A10C600010005'
$gameInputDescription = 'SInput gamepad (scpad mapping)'
$existing = Get-ItemProperty -Path $gameInputKey -Name Description -ErrorAction SilentlyContinue
if ($existing -and $existing.Description -ne $gameInputDescription) {
    Write-Warning "Another Windows.Gaming.Input mapping for 2E8A:10C6 exists ($($existing.Description)); left unchanged."
} else {
    Remove-Item $gameInputKey -Recurse -Force -ErrorAction SilentlyContinue
    $buttons = [ordered]@{
        'Gamepad\A' = 0; 'Gamepad\B' = 1; 'Gamepad\X' = 2; 'Gamepad\Y' = 3
        'Gamepad\DPadUp' = 4; 'Gamepad\DPadDown' = 5; 'Gamepad\DPadLeft' = 6; 'Gamepad\DPadRight' = 7
        'Gamepad\LeftThumbstickButton' = 8; 'Gamepad\RightThumbstickButton' = 9
        'Gamepad\LeftShoulder' = 10; 'Gamepad\RightShoulder' = 11; 'Gamepad\Menu' = 16; 'Gamepad\View' = 17
        'UINavigation\Accept' = 0; 'UINavigation\Cancel' = 1; 'UINavigation\Context1' = 2; 'UINavigation\Context2' = 3
        'UINavigation\PrimaryUp' = 4; 'UINavigation\PrimaryDown' = 5; 'UINavigation\PrimaryLeft' = 6; 'UINavigation\PrimaryRight' = 7
        'UINavigation\PageLeft' = 10; 'UINavigation\PageRight' = 11; 'UINavigation\Menu' = 16; 'UINavigation\View' = 17
    }
    # Axis index, and whether WGI must invert it (SInput's Y axes are down-positive, WGI's up-positive).
    $axes = [ordered]@{
        LeftThumbstickX = 0, 0; LeftThumbstickY = 1, 1; RightThumbstickX = 2, 0; RightThumbstickY = 5, 1
        LeftTrigger = 3, 0; RightTrigger = 4, 0
    }
    New-Item -Path $gameInputKey -Force | Out-Null
    Set-ItemProperty -Path $gameInputKey -Name Description -Value $gameInputDescription
    foreach ($b in $buttons.Keys) {
        $k = New-Item -Path "$gameInputKey\$b" -Force
        New-ItemProperty -Path $k.PSPath -Name ButtonIndex -PropertyType DWord -Value $buttons[$b] | Out-Null
    }
    foreach ($a in $axes.Keys) {
        $k = New-Item -Path "$gameInputKey\Gamepad\$a" -Force
        New-ItemProperty -Path $k.PSPath -Name AxisIndex -PropertyType DWord -Value $axes[$a][0] | Out-Null
        New-ItemProperty -Path $k.PSPath -Name Invert -PropertyType DWord -Value $axes[$a][1] | Out-Null
    }
    Write-Host 'Mapped the SInput pad (2E8A:10C6) for Windows.Gaming.Input and GameInput.'
}

Start-Sleep -Seconds 2
Get-PnpDevice -Class System | Where-Object FriendlyName -like '*scpad*' | Format-Table -AutoSize Status, FriendlyName, InstanceId
if ($reboot) { Write-Warning 'Windows asks for a restart to finish installing.' }
Write-Host "scpad beta driver installed. To remove it, run $root\uninstall.ps1 as administrator."
if ($reboot) { exit 3010 }
exit 0
