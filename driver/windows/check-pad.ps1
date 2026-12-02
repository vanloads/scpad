# SPDX-License-Identifier: GPL-3.0-or-later
# Check how Windows built a pad's device stack. Needs the driver installed and the `lifecycle` example
# built (cargo build -p scpad-client --example lifecycle). It creates one pad for 20 seconds, prints
# what Windows made of it, and checks:
#   1. the pad's VHF device lists VHF\SCPAD_SINPUT_PAD and runs the inbox HID stack (mshidkmdf);
#   2. its HID collection lists HID\SCPAD_SINPUT_PAD (after VHF's own HID\HID_DEVICE_SYSTEM_VHF);
#   3. Windows chose scpadpad for that collection (scpadpad.inf, service WUDFRd, no filters).
#
#   powershell -ExecutionPolicy Bypass -File driver\windows\check-pad.ps1
param([string]$Lifecycle = (Join-Path $PSScriptRoot '..\..\target\debug\examples\lifecycle.exe'))
$ErrorActionPreference = 'Stop'
$PadId = 'SCPAD_SINPUT_PAD'

$demo = Start-Process -FilePath (Resolve-Path $Lifecycle).Path -ArgumentList 'hold' -PassThru -NoNewWindow
$null = $demo.Handle # keeps the exit code readable after the process ends
try {
    Start-Sleep -Seconds 6 # the pad appears, and Windows installs its drivers the first time
    $rows = @(Get-PnpDevice -PresentOnly -Class HIDClass | Where-Object {
            $_.InstanceId -like '*VHF*' -or ($_.HardwareID -join ';') -like "*$PadId*"
        } | ForEach-Object {
            $id = $_.InstanceId
            $get = { param($key) (Get-PnpDeviceProperty -InstanceId $id -KeyName "DEVPKEY_Device_$key" -ErrorAction SilentlyContinue).Data }
            [pscustomobject]@{
                InstanceId   = $id
                Name         = $_.FriendlyName
                HardwareIds  = @($_.HardwareID)
                Service      = & $get Service
                Inf          = & $get DriverInfPath
                Parent       = & $get Parent
                UpperFilters = @(& $get UpperFilters)
                LowerFilters = @(& $get LowerFilters)
                Container    = & $get ContainerId
            }
        })
} finally {
    $demo.WaitForExit()
}
foreach ($r in $rows) {
    Write-Host "--- $($r.InstanceId)"
    Write-Host "    name: $($r.Name)"
    Write-Host "    hardware ids: $($r.HardwareIds -join ' ; ')"
    Write-Host "    service: $($r.Service)   inf: $($r.Inf)   filters: upper [$($r.UpperFilters -join ',')] lower [$($r.LowerFilters -join ',')]"
    Write-Host "    parent: $($r.Parent)   container: $($r.Container)"
}
if ($demo.ExitCode -ne 0) { Write-Host 'CHECK FAILED: the pad could not be created (see the lifecycle output above).'; exit 1 }

$failed = @()
$vhf = @($rows | Where-Object { $_.InstanceId -like 'VHF\*' -and $_.HardwareIds -contains "VHF\$PadId" })
if (-not $vhf) {
    $failed += "1: no VHF device lists the hardware id VHF\$PadId (VHF or Plug and Play rejected VHF_CONFIG.HardwareIDs; see the System log, Application Popup event 56)."
} elseif ($vhf[0].Service -ne 'mshidkmdf') {
    $failed += "1: the VHF device's service is '$($vhf[0].Service)', not mshidkmdf (the inbox HID stack did not bind)."
}
$c = @($rows | Where-Object { $_.InstanceId -like 'HID\*' -and $_.HardwareIds -contains "HID\$PadId" })[0]
if (-not $c) {
    $failed += "2: no HID collection has the hardware id HID\$PadId."
} else {
    $infPath = Join-Path $env:windir "INF\$($c.Inf)"
    $ours = $c.Inf -and (Test-Path $infPath) -and (Select-String -Path $infPath -Pattern '^\s*CatalogFile\s*=\s*scpadpad\.cat\s*$' -Quiet)
    if (-not $ours) { $failed += "3: the collection's driver is '$($c.Inf)', not scpadpad.inf." }
    if ($c.Service -ne 'WUDFRd') { $failed += "3: the collection's service is '$($c.Service)', not WUDFRd." }
    if ($c.UpperFilters -or $c.LowerFilters) { $failed += '3: the collection has filter drivers.' }
    if ($c.Name -ne 'Virtual Steam Controller') { $failed += "3: the collection is named '$($c.Name)'." }
}
if ($failed) {
    $failed | ForEach-Object { Write-Host "CHECK FAILED $_" }
    exit 1
}
Write-Host "PAD STACK OK: VHF device and HID collection carry $PadId; scpadpad is the collection's driver."
