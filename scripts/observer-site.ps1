param(
    [Parameter(Mandatory)][ValidateSet('github','youtube')][string]$Site,
    [ValidateSet('debug','release')][string]$Profile = 'debug',
    [switch]$Observer,
    [switch]$Baseline
)
if ($Observer -and $Baseline) { throw 'Choose only one comparison mode.' }
. "$PSScriptRoot\dev-env.ps1"
Push-Location (Split-Path -Parent $PSScriptRoot)
$oldSite = $env:WISP_TEST_SITE
$oldMode = $env:WISP_TEST_SITE_OBSERVER
$oldBaseline = $env:WISP_TEST_BASELINE
try {
    $buildArgs = @('test','--locked','--bin','wisp','--no-run','--message-format=json')
    if ($Profile -eq 'release') { $buildArgs += '--release' }
    $artifacts = cargo @buildArgs
    if ($LASTEXITCODE) { throw 'Test build failed' }
    $exe = $artifacts | ConvertFrom-Json | Where-Object {
        $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'wisp' -and $_.executable
    } | Select-Object -ExpandProperty executable -Last 1
    if (!$exe) { throw 'Missing Wisp test executable' }
    $env:WISP_TEST_SITE = $Site
    $env:WISP_TEST_SITE_OBSERVER = if ($Observer) { '1' } else { $null }
    $env:WISP_TEST_BASELINE = if ($Baseline) { '1' } else { $null }
    $mode = if ($Observer) { 'after' } else { 'before' }
    $suffix = if ($Profile -eq 'release') { '-release' } else { '' }
    $log = "$PWD\target\$Site-$mode$suffix-trace.log"
    $test = Start-Process -FilePath $exe -ArgumentList 'render_scroll_resize --ignored --nocapture' -WindowStyle Hidden -PassThru -RedirectStandardOutput $log -RedirectStandardError "$log.err"
    try {
        if (!$test.WaitForExit(35000)) {
            Stop-Process -InputObject $test -Force
            throw 'Wisp desktop test exceeded 35 seconds'
        }
        $test.WaitForExit()
        # Windows PowerShell may return a null ExitCode for Start-Process.
        $passed = Select-String -LiteralPath $log -SimpleMatch 'test result: ok. 1 passed; 0 failed' -Quiet
        if (!$passed -or ($null -ne $test.ExitCode -and $test.ExitCode -ne 0)) {
            throw "Wisp test failed. See $log.err"
        }
    } finally {
        Get-Content -LiteralPath $log | Where-Object { $_ -notmatch '^Resource ' }
        $test.Dispose()
    }
    $line = Get-Content -LiteralPath $log | Where-Object { $_ -match '^Metrics ' } | Select-Object -Last 1
    if (!$line) { throw "Missing timing report in $log" }
    $metrics = $line.Substring(8) | ConvertFrom-Json
    $label = if ($Baseline) { 'baseline' } elseif ($Observer) { 'native' } else { 'compat' }
    $out = "$PWD\target\$Site-$label$suffix"
    $line.Substring(8) | Set-Content -Encoding UTF8 -LiteralPath "$out.json"
    Copy-Item -LiteralPath "$PWD\target\$Site-$mode.png" -Destination "$out.png"
    if ($label -eq 'compat') {
        if ($Site -eq 'github' -and !$metrics.heading) { throw 'GitHub heading not visible' }
        if ($Site -eq 'youtube' -and $metrics.thumbs -lt 1) { throw 'No visible decoded YouTube thumbnail' }
    }
} finally {
    $env:WISP_TEST_SITE = $oldSite
    $env:WISP_TEST_SITE_OBSERVER = $oldMode
    $env:WISP_TEST_BASELINE = $oldBaseline
    Pop-Location
}
