param([ValidateSet('control','play')][string[]]$Modes = @('control','play'),
      [switch]$ReportOnly, [switch]$Repeat, [switch]$Gpu, [switch]$TraceAllocations)
if ($TraceAllocations -and (!$Gpu -or $ReportOnly)) { throw 'Use -TraceAllocations with a live -Gpu run.' }
$stem = if ($Gpu -and $Repeat) { 'gpu46-repeat' } elseif ($Gpu) { 'gpu46' } elseif ($Repeat) { 'native46' } else { 'media46' }
$ErrorActionPreference = 'Stop'
function Show-WispGpuReport([string]$Prefix) {
    $lines = Get-Content "$Prefix.log" -Encoding UTF8
    $lines | Where-Object { $_ -match '^(GPU |Native |Videos )' }
    $caps = @{}
    foreach ($line in [IO.File]::ReadLines("$Prefix.gst")) {
        if ($line -match 'gst_pad_get_current_caps:<([^>]+dec\d+:src|appsink\d+:sink)> get current pad caps video/x-raw') {
            $pad = $Matches[1]
            $format = [regex]::Match($line,'format=\(string\)(\w+)').Groups[1].Value
            if ($line -match 'width=\(int\)(\d+), height=\(int\)(\d+)') {
                $caps[$pad] = "$pad $format $($Matches[1])x$($Matches[2])"
            }
        }
    }
    $caps.Values | Sort-Object
    $adapters = @{}
    Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\DirectX\*' -ErrorAction SilentlyContinue |
        Where-Object AdapterLuid | ForEach-Object { $adapters['{0:X16}' -f $_.AdapterLuid] = $_.Description }
    Import-Csv "$Prefix.csv" | Group-Object engine | ForEach-Object {
        if ($_.Name -match 'luid_0x([a-f0-9]+)_0x([a-f0-9]+).*_engtype_(.+)$') {
            $id = $Matches[1] + $Matches[2]
            $peak = ($_.Group | ForEach-Object { [int]$_.percent } | Measure-Object -Maximum).Maximum
            "GPU $id $($adapters[$id]) $($Matches[3]) peak=$peak% active_samples=$($_.Count)"
        }
    }
    $initial = @{}
    $same = 0L
    foreach ($line in $lines) {
        if ($line -match '^Region (\S+) (base=\S+ start=\S+ bytes=(\d+) protect=\d+)$') {
            if ($Matches[1] -eq 'startup') { $initial[$Matches[2]] = 1 }
            if ($Matches[1].EndsWith('-settled') -and $initial.ContainsKey($Matches[2])) {
                $same += [long]$Matches[3]
            }
        }
    }
    # Matching addresses do not prove identity: Windows may recycle a region.
    "Matching large regions at startup and settled: $([math]::Round($same / 1MB,1)) MiB"
}
function Test-WispMediaTrace([string]$Mode, [string]$Prefix) {
    $log = Get-Content -LiteralPath "$Prefix.log" -Raw -Encoding UTF8
    if ($log -notmatch 'test result: ok' -or $log -notmatch 'Memory startup .*status=Complete') {
        throw "$Mode - incomplete page or interrupted test"
    }
    $videos = @($log -split '\r?\n' | Where-Object { $_ -like 'Videos *' -and $_ -ne 'Videos []' })
    $expected = if ($Repeat) { 3 } else { 1 }
    if ($videos.Count -ne $expected -or
        ([regex]::Matches($log,'Memory (startup|repeat[23]) .*status=Complete')).Count -ne $expected) {
        throw "$Mode - incomplete samples"
    }
    $viewports = @([regex]::Matches($log,'viewport=([^\r\n]+)') |
        ForEach-Object { $_.Groups[1].Value } | Sort-Object -Unique)
    if ($viewports.Count -ne 1) { throw "$Mode - inconsistent viewport" }
    if ($Mode -eq 'control') {
        if ($log -notmatch 'Media46 video request cancelled' -or $videos -notmatch '^Videos \[(\[0,true,0\],?)+\]$') {
            throw 'Control did not suppress video'
        }
    } elseif ($videos -notmatch '\[[234],false,[1-9]\d*\]') {
        throw 'No advancing video at the sample'
    }
    $gst = Get-Content -LiteralPath "$Prefix.gst" -Raw
    foreach ($kind in 'players','pools') {
        if ($kind -eq 'players') {
            $start = 'gst_play_main:<([^>]+)> Starting main thread'
            $end = 'gst_play_finalize:<([^>]+)> Finalizing'
        } else {
            $start = 'gst_buffer_pool_init:<[^>]+@([0-9A-Fa-f]+)> created'
            $end = 'gst_buffer_pool_finalize:<[^>]+> ([0-9A-Fa-f]+) finalize'
        }
        # Compare multisets, including addresses reused by later pools.
        $created = @([regex]::Matches($gst,$start) | ForEach-Object { $_.Groups[1].Value } | Sort-Object)
        $released = @([regex]::Matches($gst,$end) | ForEach-Object { $_.Groups[1].Value } | Sort-Object)
        if (($Mode -eq 'play' -and !$created.Count) -or ($created -join ',') -ne ($released -join ',')) {
            throw "$Mode - missing or unmatched $kind"
        }
        "$Mode $kind created=$($created.Count) finalized=$($released.Count)"
    }
    if ($Repeat) {
        $log -split '\r?\n' | Where-Object { $_ -match '^(Native |LFH |Memory .*-(closed|settled|lfh) )' }
    }
    if ($Gpu) { Show-WispGpuReport $Prefix }
}
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    if ($ReportOnly) {
        foreach ($mode in $Modes) { Test-WispMediaTrace $mode "$PWD\target\$stem-$mode" }
        return
    }
    . "$PSScriptRoot\dev-env.ps1"
    $build = cargo test --offline --release --locked --bin wisp --no-run --message-format=json-render-diagnostics
    if ($LASTEXITCODE) { throw 'Test build failed' }
    $exe = $build | ConvertFrom-Json | Where-Object {
        $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'wisp' -and $_.executable
    } | Select-Object -ExpandProperty executable -Last 1
    if (!$exe) { throw 'Missing test executable' }
    foreach ($mode in $Modes) {
        $prefix = "$PWD\target\$stem-$mode"
        $info = [Diagnostics.ProcessStartInfo]::new($exe, 'render_scroll_resize --ignored --nocapture')
        $info.UseShellExecute = $false
        $info.CreateNoWindow = $true
        $info.RedirectStandardOutput = $true
        $info.RedirectStandardError = $true
        $vars = $info.EnvironmentVariables
        foreach ($key in @($vars.Keys)) {
            if ($key -like 'WISP_TEST_*') { $vars.Remove($key) }
        }
        $vars['WISP_TEST_MEMORY46'] = 'startup'
        if ($Repeat) { $vars['WISP_TEST_REPEAT46'] = '1' }
        $vars['WISP_TEST_SITE'] = 'github'
        if ($mode -eq 'control') { $vars['WISP_TEST_NO_VIDEO46'] = '1' }
        # Measure the deployed plugin set even when the test binary lives in deps.
        $runtime = (Resolve-Path -LiteralPath $RuntimeDir).Path
        $vars['GST_PLUGIN_SYSTEM_PATH_1_0'] = "$runtime\gst-plugins"
        $vars['GST_PLUGIN_SCANNER_1_0'] = "$runtime\gst-plugin-scanner.exe"
        $vars.Remove('GST_PLUGIN_PATH')
        $vars.Remove('GST_PLUGIN_PATH_1_0')
        $vars['GST_REGISTRY_1_0'] = "$runtime\..\media-memory-registry.bin"
        $vars['GST_DEBUG_FILE'] = "target/$stem-$mode.gst"
        $vars['GST_DEBUG_NO_COLOR'] = '1'
        $vars['GST_DEBUG'] = 'gst-play:7,bufferpool:5'
        if ($Gpu) {
            $vars['WISP_TEST_GPU46'] = '1'
            $vars['GST_DEBUG'] += ',GST_ELEMENT_FACTORY:4,GST_CAPS:5'
        }
        $p = $null
        $recording = $false
        try {
            if ($TraceAllocations) {
                wpr -start VirtualAllocation -filemode
                if ($LASTEXITCODE) { throw 'WPR could not start. Check elevation and active sessions.' }
                $recording = $true
            }
            $p = [Diagnostics.Process]::Start($info)
            if ($Gpu) { "Wisp test PID $($p.Id)" | Set-Content "$prefix.pid" }
            $out = $p.StandardOutput.ReadToEndAsync()
            $err = $p.StandardError.ReadToEndAsync()
            if ($Gpu) {
                $clock = [Diagnostics.Stopwatch]::StartNew()
                $filter = "Name LIKE 'pid_$($p.Id)_%'"
                $samples = while ($clock.Elapsed.TotalSeconds -lt 30 -and !$p.WaitForExit(950)) {
                    $ms = $clock.ElapsedMilliseconds
                    foreach ($counter in Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine -Filter $filter) {
                        if ($counter.Name.StartsWith("pid_$($p.Id)_") -and $counter.UtilizationPercentage -gt 0) {
                            [pscustomobject]@{ms=$ms; engine=$counter.Name; percent=$counter.UtilizationPercentage}
                        }
                    }
                }
                $samples | Export-Csv "$prefix.csv" -NoTypeInformation
            }
            $timeout = !$p.WaitForExit(110000)
            if ($timeout) { $p.Kill(); $p.WaitForExit() }
            $out.Result | Set-Content "$prefix.log" -Encoding UTF8
            $err.Result | Set-Content "$prefix.err" -Encoding UTF8
            if ($timeout) { throw "Timeout: $mode. See $prefix.err" }
            if ($p.ExitCode) { throw "Test failed: $prefix.err" }
            Test-WispMediaTrace $mode $prefix
            if (!$Repeat) {
                $out.Result -split '\r?\n' | Where-Object { $_ -match '^(Videos|Memory|Components|Media46)' }
            }
        } finally {
            if ($p) {
                if (!$p.HasExited) { $p.Kill() }
                $p.Dispose()
            }
            if ($recording) {
                wpr -stop "$prefix.etl"
                if ($LASTEXITCODE) { throw "WPR failed to save $prefix.etl" }
            }
        }
    }
} finally {
    Pop-Location
}
