# SPDX-License-Identifier: GPL-3.0-or-later
# Build the UNSIGNED scpad driver package into target\driver\package: scpad (the pad host) and
# scpadpad (names the pads), a .dll, .inf and .cat each, plus the scripts in install\. Needs Visual
# Studio's C++ build tools. The WDK is not installed: Microsoft's official WDK NuGet package is
# downloaded once into target\wdk (or pass -Wdk / set SCPAD_WDK to an unpacked package's "c" folder).
#   powershell -ExecutionPolicy Bypass -File driver\windows\build.ps1
param(
    [string]$Wdk = $env:SCPAD_WDK,
    [string]$Out = (Join-Path $PSScriptRoot '..\..\target\driver'),
    [string]$Version = '0.0.1.0',
    [string]$WdkVersion = '10.0.26100.6584'
)
$ErrorActionPreference = 'Stop'
if (-not $Wdk) {
    $wdkRoot = Join-Path $PSScriptRoot "..\..\target\wdk\$WdkVersion"
    $Wdk = Join-Path $wdkRoot 'c'
    if (-not (Test-Path (Join-Path $Wdk 'Include'))) {
        Write-Host "Downloading Microsoft.Windows.WDK.x64 $WdkVersion from nuget.org (about 110 MB, once)..."
        New-Item -ItemType Directory -Force $wdkRoot | Out-Null
        $zip = Join-Path $wdkRoot 'wdk.zip'
        $ProgressPreference = 'SilentlyContinue'
        Invoke-WebRequest "https://api.nuget.org/v3-flatcontainer/microsoft.windows.wdk.x64/$WdkVersion/microsoft.windows.wdk.x64.$WdkVersion.nupkg" -OutFile $zip
        Expand-Archive $zip $wdkRoot -Force
        Remove-Item $zip
    }
}
$Wdk = (Resolve-Path $Wdk).Path
$Out = (New-Item -ItemType Directory -Force $Out).FullName
$pkg = (New-Item -ItemType Directory -Force "$Out\package").FullName
$obj = (New-Item -ItemType Directory -Force "$Out\obj").FullName

$sdkVer = (Get-ChildItem (Join-Path $Wdk 'Include') -Directory | Where-Object Name -like '10.*' | Sort-Object Name | Select-Object -Last 1).Name
$bin = "$Wdk\bin\$sdkVer"
$infverif = Get-ChildItem "$Wdk\tools" -Recurse -Filter infverif.exe | Where-Object FullName -like '*x64*' | Select-Object -First 1
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$env:PATH = "$(Split-Path $vswhere);$env:PATH"   # vcvars64.bat looks for vswhere on PATH
$vs = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $vs) { throw 'No Visual Studio C++ build tools found (vswhere).' }
$vcvars = Join-Path $vs 'VC\Auxiliary\Build\vcvars64.bat'

$umdf = '2.31'   # ships with Windows 10 2004 (19041), our minimum
$inc = "$Wdk\Include\wdf\umdf\$umdf", "$Wdk\Include\$sdkVer\shared", "$Wdk\Include\$sdkVer\um", $PSScriptRoot |
    ForEach-Object { "/I`"$_`"" }
$defs = '/DUMDF_VERSION_MAJOR=2 /DUMDF_VERSION_MINOR=31 /DUNICODE /D_UNICODE /DNTDDI_VERSION=0x0A000008 /D_WIN32_WINNT=0x0A00 /DWINVER=0x0A00'
$libs = "`"$Wdk\Lib\wdf\umdf\x64\$umdf\WdfDriverStubUm.lib`" kernel32.lib ntdll.lib"
# Each driver and the libraries it needs beyond $libs: scpad also needs VHF's user-mode library.
$drivers = [ordered]@{ scpad = "`"$Wdk\Lib\$sdkVer\um\x64\VhfUm.lib`""; scpadpad = '' }
foreach ($n in $drivers.Keys) {
    # C4324 (struct padded for alignment) is raised inside wdfrequest.h itself.
    $cl = "cl /nologo /c /W4 /WX /wd4324 /O2 /GS /guard:cf /Qspectre- /Zi $defs $($inc -join ' ') /Fo`"$obj\$n.obj`" /Fd`"$obj\$n.pdb`" `"$PSScriptRoot\$n.c`""
    $link = "link /nologo /DLL /GUARD:CF /DEBUG /INCREMENTAL:NO /OPT:REF /OPT:ICF /OUT:`"$Out\$n.dll`" /PDB:`"$Out\$n.pdb`" `"$obj\$n.obj`" $libs $($drivers[$n])"
    cmd /c "`"$vcvars`" >nul && $cl && $link"
    if ($LASTEXITCODE -ne 0) { throw "${n}: compile/link failed ($LASTEXITCODE)" }
    Copy-Item "$Out\$n.dll", "$PSScriptRoot\$n.inf" $pkg -Force

    # INF: stamp the driver and UMDF library versions, then verify.
    & "$bin\x64\stampinf.exe" -f "$pkg\$n.inf" -d * -a amd64 -v $Version -u "$umdf.0" -x | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "${n}: stampinf failed" }
    & $infverif.FullName /w /v "$pkg\$n.inf" | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "${n}: infverif failed" }
}
Copy-Item "$PSScriptRoot\install\*.ps1" $pkg -Force
# One (unsigned) catalog per INF.
& "$bin\x86\Inf2Cat.exe" /driver:"$pkg" /os:10_VB_X64,10_CO_X64 /uselocaltime | Out-Host
if ($LASTEXITCODE -ne 0) { throw 'Inf2Cat failed' }
foreach ($n in $drivers.Keys) {
    if (-not (Test-Path "$pkg\$n.cat")) { throw "Inf2Cat made no $n.cat" }
}
Write-Host "UNSIGNED package: $pkg (scpad and scpadpad: a .dll, .inf and .cat each, and the install scripts)"
