param([Parameter(Mandatory)][string]$Sdk, [Parameter(Mandatory)][string]$Version)
$ErrorActionPreference = 'Stop'
$source = Join-Path $PSScriptRoot '..\vendor\gstplay'
$out = Join-Path $PSScriptRoot "..\target\gstplay-1.28.10-sdk-$Version"
$dll = Join-Path $out 'gstplay-1.0-0.dll'
$inputs = @(Get-ChildItem -LiteralPath $source -File | Where-Object Extension -In '.c','.h') + (Get-Item $PSCommandPath) + (Get-Item "$Sdk\bin\gstplay-1.0-0.dll")
if (Test-Path -LiteralPath $dll) {
    $built = (Get-Item -LiteralPath $dll).LastWriteTimeUtc
    if (-not ($inputs | Where-Object LastWriteTimeUtc -gt $built)) { return }
}
New-Item -ItemType Directory -Path $out -Force | Out-Null
$files = (Get-ChildItem -Path "$source\*.c").FullName
$includes = @('include','include\glib-2.0','lib\glib-2.0\include','include\gstreamer-1.0','include\orc-0.4') |
    ForEach-Object { "/I$Sdk\$_" }
$libs = 'gstpbutils-1.0.lib','gsttag-1.0.lib','gstvideo-1.0.lib','gstaudio-1.0.lib','gstbase-1.0.lib','gstreamer-1.0.lib','gobject-2.0.lib','glib-2.0.lib'
Push-Location -LiteralPath $out
try {
    clang-cl.exe /nologo /MD /LD /O2 /std:c11 /DBUILDING_GST_PLAY /D_CRT_SECURE_NO_WARNINGS @includes @files /Fegstplay-1.0-0.dll /link "/LIBPATH:$Sdk\lib" @libs
    if ($LASTEXITCODE) { throw "GstPlay compilation failed ($LASTEXITCODE)" }
} finally {
    Pop-Location
}
