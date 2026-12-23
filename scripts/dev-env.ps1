# Dot-source this file in PowerShell before building or launching Wisp.
param([string]$RuntimeDir = "$PSScriptRoot\..\target\release")
# Servo's longest WPT paths exceed MAX_PATH under the usual user profile.
if (-not $env:CARGO_HOME -and (Test-Path 'C:\wisp\git\db\servo-e53a6e7b994a25fe')) {
    $env:CARGO_HOME = 'C:\wisp'
}
$gstRoot = $env:GSTREAMER_1_0_ROOT_MSVC_X86_64
if (-not $gstRoot) {
    $gstRoot = "$env:LOCALAPPDATA\Programs\gstreamer\1.0\msvc_x86_64"
    if (-not (Test-Path $gstRoot)) { $gstRoot = "$env:ProgramFiles\gstreamer\1.0\msvc_x86_64" }
}
$env:GSTREAMER_1_0_ROOT_MSVC_X86_64 = $gstRoot
$env:GST_PLUGIN_SCANNER = "$gstRoot\libexec\gstreamer-1.0\gst-plugin-scanner.exe"
# Repeated site tests share a PowerShell process. Cargo rebuilds the native
# image and media dependencies whenever this string changes.
if (($env:PKG_CONFIG_PATH -split ';')[0] -ne "$gstRoot\lib\pkgconfig") {
    $env:PKG_CONFIG_PATH = "$gstRoot\lib\pkgconfig;$env:PKG_CONFIG_PATH"
}
if (-not $env:LIBCLANG_PATH) {
    $env:LIBCLANG_PATH = "$env:ProgramFiles\LLVM\bin"
    if (-not (Test-Path "$env:LIBCLANG_PATH\libclang.dll")) {
        $env:LIBCLANG_PATH = "$env:LOCALAPPDATA\Programs\Wisp-LLVM-23\bin"
    }
}
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
$cmakeRoot = "$vs\Common7\IDE\CommonExtensions\Microsoft\CMake"
$pythonRoot = "$env:LOCALAPPDATA\Programs\Python\Python312"
if (-not (Test-Path "$pythonRoot\python.exe")) {
    $pythonRoot = "$env:LOCALAPPDATA\Programs\Wisp-Python312\tools"
}
$env:Path = "$gstRoot\bin;$env:LIBCLANG_PATH;$cmakeRoot\CMake\bin;$cmakeRoot\Ninja;$pythonRoot;$env:Path"
$gstVersion = pkg-config --modversion gstreamer-play-1.0
if ($gstVersion -notin '1.28.9','1.28.10') { throw "Unsupported GstPlay SDK: $gstVersion" }
& "$PSScriptRoot\build-gstplay.ps1" -Sdk $gstRoot -Version $gstVersion
$playDir = "$PSScriptRoot\..\target\gstplay-1.28.10-sdk-$gstVersion"
$env:Path = "$playDir;$env:Path"
$playDll = "$playDir\gstplay-1.0-0.dll"
& "$PSScriptRoot\stage-runtime.ps1" -Sdk $gstRoot -PlayDll $playDll -Destination $RuntimeDir
