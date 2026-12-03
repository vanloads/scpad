# SPDX-License-Identifier: GPL-3.0-or-later
# Remove the scpad driver completely: its devices, its package (and the scpadpad one of earlier betas), the
# beta certificate, the controller name, the gamepad mapping and the staged files. Close apps using
# scpad first: Windows waits for open pads before it removes the device. Run from an Administrator PowerShell:
#   powershell -ExecutionPolicy Bypass -File uninstall.ps1
$ErrorActionPreference = 'Stop'
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $admin) { throw 'Run this from an Administrator PowerShell.' }

# 1. The Root\scpad host (its pads go with it), then the pads Windows remembers from earlier (one
#    entry per controller serial): each pad's VHF device and the HID collection on it, collections
#    first.
Write-Host '1/5 Removing the scpad devices...'
Get-PnpDevice -Class System -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains 'Root\scpad' } |
    ForEach-Object { pnputil /remove-device "$($_.InstanceId)" | Out-Host }
$pads = @(Get-PnpDevice -Class HIDClass -ErrorAction SilentlyContinue |
    Where-Object { $_.HardwareID -contains 'HID\SCPAD_SINPUT_PAD' -or $_.HardwareID -contains 'VHF\SCPAD_SINPUT_PAD' })
$pads | Sort-Object { $_.HardwareID -contains 'VHF\SCPAD_SINPUT_PAD' } |
    ForEach-Object { pnputil /remove-device "$($_.InstanceId)" | Out-Null }
if ($pads.Count) { Write-Host "Removed $($pads.Count) remembered pad device(s)." }

# 2. The driver store keeps each package as an oemN.inf copy; ours have catalog scpad.cat
#    (or scpadpad.cat, from an earlier beta).
Write-Host '2/5 Removing the driver packages...'
Get-ChildItem (Join-Path $env:windir 'INF\oem*.inf') -ErrorAction SilentlyContinue |
    Where-Object { Select-String -Path $_.FullName -Pattern '^\s*CatalogFile\s*=\s*scpad(pad)?\.cat\s*$' -Quiet } |
    ForEach-Object { pnputil /delete-driver $_.Name /uninstall /force | Out-Host }

# 3. The beta certificate (public part only; install-beta.ps1 already deleted its private key).
Write-Host '3/5 Removing the beta certificate...'
foreach ($storeName in 'Root', 'TrustedPublisher', 'My') {
    Get-ChildItem "Cert:\LocalMachine\$storeName" | Where-Object Subject -eq 'CN=scpad beta driver (this PC only)' | ForEach-Object {
        Remove-Item $_.PSPath -DeleteKey -ErrorAction SilentlyContinue
        Write-Host "Removed certificate $($_.Thumbprint) from LocalMachine\$storeName"
    }
}

# 4. The joy.cpl names set by install-beta.ps1.
Write-Host '4/5 Removing the controller name and gamepad mapping...'
foreach ($id in 'VID_2E8A&PID_10C6', 'VID_1209&PID_0001') {
    Remove-Item "HKLM:\SYSTEM\CurrentControlSet\Control\MediaProperties\PrivateProperties\Joystick\OEM\$id" -Recurse -Force -ErrorAction SilentlyContinue
}

# The Windows.Gaming.Input / GameInput mapping install-beta.ps1 wrote (only ours).
$gameInputKey = 'HKLM:\SYSTEM\CurrentControlSet\Control\GameInput\Devices\2E8A10C600010005'
$mapping = Get-ItemProperty -Path $gameInputKey -Name Description -ErrorAction SilentlyContinue
if ($mapping -and $mapping.Description -eq 'SInput gamepad (scpad mapping)') {
    Remove-Item $gameInputKey -Recurse -Force
    Write-Host 'Removed the Windows.Gaming.Input mapping.'
}

Write-Host '5/5 Removing staged files...'
Remove-Item (Join-Path $env:ProgramData 'scpad') -Recurse -Force -ErrorAction SilentlyContinue
Write-Host 'scpad driver removed.'
