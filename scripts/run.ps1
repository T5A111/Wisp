param(
    [string]$Url = 'wisp:home',
    [ValidateSet('debug','release')][string]$Profile = 'release'
)
$ErrorActionPreference = 'Stop'
$exe = "$PSScriptRoot\..\target\$Profile\wisp.exe"
if (!(Test-Path -LiteralPath $exe)) { throw "Build the $Profile executable first." }
. "$PSScriptRoot\dev-env.ps1"
& $exe $Url
