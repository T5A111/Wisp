param(
    [string]$Url = 'about:blank',
    [switch]$Layout,
    [ValidateSet('debug','release')][string]$Profile = 'debug'
)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\dev-env.ps1"
$root = Split-Path -Parent $PSScriptRoot
if ($Layout) {
    $bytes = [IO.File]::ReadAllBytes("$root\tests\phase1.html")
    $Url = 'data:text/html;charset=utf-8;base64,' + [Convert]::ToBase64String($bytes)
}
$exe = "$root\target\$Profile\wisp.exe"
if (-not (Test-Path $exe)) { throw "Build the $Profile executable first." }
$app = Start-Process -FilePath $exe -ArgumentList ('"' + $Url + '"') -PassThru
Start-Sleep -Seconds 15
foreach ($sample in 1..5) {
    $app.Refresh()
    if ($app.HasExited) { throw "Wisp exited with code $($app.ExitCode)" }
    [pscustomobject]@{
        PID = $app.Id
        RSS_MiB = [math]::Round($app.WorkingSet64 / 1MB, 2)
        Private_MiB = [math]::Round($app.PrivateMemorySize64 / 1MB, 2)
        Title = $app.MainWindowTitle
    }
    Start-Sleep -Seconds 1
}
