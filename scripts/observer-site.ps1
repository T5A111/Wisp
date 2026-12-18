param(
    [Parameter(Mandatory)][ValidateSet('github','youtube','youtube-home','ratings')][string]$Site,
    [ValidateSet('debug','release')][string]$Profile = 'debug',
    # Native is already the default. Keep -Observer as a legacy alias.
    [Alias('Observer')][switch]$Native,
    [switch]$Fallback,
    [switch]$Baseline
)
if (($Native -and $Fallback) -or ($Baseline -and ($Native -or $Fallback))) {
    throw 'Choose only one comparison mode.'
}
. "$PSScriptRoot\dev-env.ps1"
Push-Location (Split-Path -Parent $PSScriptRoot)
$oldSite = $env:WISP_TEST_SITE
$oldMode = $env:WISP_TEST_SITE_OBSERVER
$oldBaseline = $env:WISP_TEST_BASELINE
$oldFallback = $env:WISP_TEST_FALLBACK
$oldSkip = $env:WISP_TEST_SKIP_SCRIPT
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
    $env:WISP_TEST_SITE_OBSERVER = if ($Native) { '1' } else { $null }
    $env:WISP_TEST_FALLBACK = if ($Fallback) { '1' } else { $null }
    $env:WISP_TEST_SKIP_SCRIPT = $null
    $env:WISP_TEST_BASELINE = if ($Baseline) { '1' } else { $null }
    $mode = if ($Native) { 'after' } else { 'before' }
    $label = if ($Baseline) { 'baseline' } elseif ($Native) { 'native' } elseif ($Fallback) { 'fallback' } else { 'compat' }
    $suffix = if ($Profile -eq 'release') { '-release' } else { '' }
    $trace = if ($Baseline -or $Fallback) { $label } else { $mode }
    $log = "$PWD\target\$Site-$trace$suffix-trace.log"
    $test = Start-Process -FilePath $exe -ArgumentList 'render_scroll_resize --ignored --nocapture' -WindowStyle Hidden -PassThru -RedirectStandardOutput $log -RedirectStandardError "$log.err"
    try {
        $elapsed = [Diagnostics.Stopwatch]::StartNew()
        while (!$test.WaitForExit(250)) {
            $test.Refresh()
            if ($test.HasExited) { break }
            if ($test.WorkingSet64 -gt 3GB -or $elapsed.Elapsed.TotalSeconds -gt 35) {
                $rss = [math]::Round($test.WorkingSet64 / 1MB)
                $test.Kill()
                [void]$test.WaitForExit(5000)
                throw "Wisp desktop test stopped at $rss MiB after $($elapsed.Elapsed.TotalSeconds) s (limits 3 GiB / 35 s)"
            }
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
    $out = "$PWD\target\$Site-$label$suffix"
    $line.Substring(8) | Set-Content -Encoding UTF8 -LiteralPath "$out.json"
    Copy-Item -LiteralPath "$PWD\target\$Site-$mode.png" -Destination "$out.png"
    if ($label -eq 'compat') {
        if ($Site -eq 'github' -and !$metrics.heading) { throw 'GitHub heading not visible' }
        if ($Site -eq 'youtube-home' -and !$env:WISP_TEST_ICON_AB -and !$env:WISP_TEST_WIDE) {
            $rows = @($metrics.icons.mini | Where-Object { $_.iconOnly -and $_.row.box[2] -gt 0 })
            if (!$rows.Count) { throw 'No visible icon-only mini guide rows to test' }
            foreach ($row in $rows) {
                $svg = $row.chain | Where-Object tag -eq 'svg'
                if (!$row.paths -or !$svg -or $svg.box[2] -le 0 -or $svg.box[3] -le 0) {
                    throw 'Mini guide SVG missing or collapsed'
                }
            }
            Write-Output "Mini guide SVGs with layout: $($rows.Count)"
        }
        if ($Site -eq 'youtube' -and $metrics.thumbs -lt 1) { throw 'No visible decoded YouTube thumbnail' }
    }
} finally {
    $env:WISP_TEST_SITE = $oldSite
    $env:WISP_TEST_SITE_OBSERVER = $oldMode
    $env:WISP_TEST_BASELINE = $oldBaseline
    $env:WISP_TEST_FALLBACK = $oldFallback
    $env:WISP_TEST_SKIP_SCRIPT = $oldSkip
    Pop-Location
}
