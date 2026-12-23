# Build the installer and the signed description that installed copies look for.
#
#     .\scripts\release.ps1 -Key $HOME\.wisp-release\update.key
#
# The version is the one in Cargo.toml. Upload the three files of target\dist to a
# GitHub release. `-Version` and `-Program` pack something else, for tests.
param(
    [string]$Key = "$HOME\.wisp-release\update.key",
    [string]$Version,
    [string]$Program,
    [string]$Out,
    [switch]$KeepStage
)
$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath("$PSScriptRoot\..")
if (-not (Test-Path -LiteralPath $Key)) { throw "The signing key is missing: $Key" }
if (-not $Out) { $Out = "$root\target\dist" }
Push-Location $root
try {
    . "$PSScriptRoot\dev-env.ps1"
    function Invoke-Checked([string]$Name, [string[]]$Arguments) {
        & $Name @Arguments
        if ($LASTEXITCODE) { throw "$Name failed with $LASTEXITCODE" }
    }
    if (-not $Program) {
        Invoke-Checked cargo @('build', '--release', '--locked')
        $Program = "$root\target\release\wisp.exe"
    }
    if (-not $Version) {
        $Version = (Select-String -LiteralPath Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
    }
    # The installer has no other files, so it brings the C runtime inside.
    $env:RUSTFLAGS = '-C target-feature=+crt-static'
    Invoke-Checked cargo @('build', '--release', '--locked', '--manifest-path', 'setup\Cargo.toml', '--target-dir', 'target\setup')
    $env:RUSTFLAGS = $null

    $stage = "$root\target\release-stage"
    if (-not ($KeepStage -and (Test-Path "$stage\licenses\rust.txt"))) {
        # Only what belongs to this release, apart from the folder of daily builds.
        if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
        New-Item -ItemType Directory -Path "$stage\runtime" | Out-Null
        & "$PSScriptRoot\stage-runtime.ps1" -Sdk $gstRoot -PlayDll $playDll -Destination "$stage\runtime"
        $crt = Get-ChildItem "$vs\VC\Redist\MSVC\*\x64\*.CRT" -Directory |
            Sort-Object { [version]$_.Parent.Parent.Name } | Select-Object -Last 1
        if (-not $crt) { throw 'The Visual C++ runtime is missing.' }
        Copy-Item "$($crt.FullName)\*.dll" "$stage\runtime"
        Invoke-Checked python @('scripts\licenses.py', $gstRoot, "$stage\licenses")
    }
    Invoke-Checked "$root\target\setup\release\pack.exe" @('build', $Version, $Program,
        "$stage\runtime", "$stage\licenses", "$root\target\setup\release\wisp-setup.exe",
        $Key, 'assets\update-key.pub', $Out)
}
finally { Pop-Location }
