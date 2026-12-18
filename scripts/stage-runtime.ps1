param(
    [Parameter(Mandatory)][string]$Sdk,
    [Parameter(Mandatory)][string]$PlayDll,
    [string]$Destination = "$PSScriptRoot\..\target\release"
)
$ErrorActionPreference = 'Stop'
$release = [IO.Path]::GetFullPath($Destination)
$sdkPath = (Get-Item -LiteralPath $Sdk).FullName.TrimEnd('\')
if (($release.TrimEnd('\') + '\').StartsWith($sdkPath + '\', [StringComparison]::OrdinalIgnoreCase)) {
    throw 'The runtime must be staged outside the GStreamer SDK.'
}
$plugins = Join-Path $release 'gst-plugins'
$play = Get-Item -LiteralPath $PlayDll
$scanner = Get-Item -LiteralPath "$Sdk\libexec\gstreamer-1.0\gst-plugin-scanner.exe"
$names = (Get-Content "$PSScriptRoot\gst-plugins.txt" | Where-Object { $_ -match '^\w' }) -split '\s+'
$files = foreach ($name in $names) {
    Get-Item -LiteralPath "$Sdk\lib\gstreamer-1.0\gst$name.dll"
}
if (Test-Path -LiteralPath $plugins) {
    if ((Get-Item -LiteralPath $plugins).Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw 'Refusing to change a linked plugin directory.'
    }
    $extras = Get-ChildItem -LiteralPath $plugins -Filter 'gst*.dll' -File |
        Where-Object { $_.Name -notin $files.Name }
    if ($extras) {
        # Preserve previous deployments outside the scanner's search directory.
        $backup = Join-Path $PSScriptRoot "..\target\plugins-backup-$([guid]::NewGuid())"
        New-Item -ItemType Directory -Path $backup | Out-Null
        foreach ($old in $extras) {
            Move-Item -LiteralPath $old.FullName -Destination $backup
        }
    }
}
New-Item -ItemType Directory -Path $plugins -Force | Out-Null

function Copy-WispRuntimeFile([System.IO.FileInfo]$Source, [string]$Directory) {
    $dest = Join-Path $Directory $Source.Name
    $old = Get-Item -LiteralPath $dest -ErrorAction SilentlyContinue
    if ($old -and $old.Length -eq $Source.Length -and
        $old.LastWriteTimeUtc -eq $Source.LastWriteTimeUtc) { return }
    Copy-Item -LiteralPath $Source.FullName -Destination $dest -Force
}

# Plugins load additional libraries dynamically, beyond wisp.exe's imports.
foreach ($file in Get-ChildItem -LiteralPath "$Sdk\bin" -Filter '*.dll' -File) {
    if ($file.Name -ne 'gstplay-1.0-0.dll') {
        Copy-WispRuntimeFile $file $release
    }
}
Copy-WispRuntimeFile $play $release
Copy-WispRuntimeFile $scanner $release
foreach ($file in $files) {
    Copy-WispRuntimeFile $file $plugins
}
