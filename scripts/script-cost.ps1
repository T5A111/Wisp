param(
    [ValidateSet('github','youtube','youtube-home','ratings')][string]$Site = 'youtube-home',
    [ValidateRange(1,10)][int]$Rounds = 1,
    [ValidateRange(1,100)][int]$StartRound = 1,
    [ValidateSet('full','svg','containers','animations','visibility','baseline','fallback')]
    [string[]]$Modes = @('full','svg','containers','animations','visibility','baseline','fallback'),
    [switch]$ReportOnly
)
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    if (!$ReportOnly) {
        . "$PSScriptRoot\dev-env.ps1"
        $build = cargo test --release --offline --locked --bin wisp --no-run --message-format=json-render-diagnostics
        if ($LASTEXITCODE) { throw 'Test build failed' }
        $exe = $build | ConvertFrom-Json | Where-Object {
            $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'wisp' -and $_.executable
        } | Select-Object -ExpandProperty executable -Last 1
        if (!$exe) { throw 'Missing Wisp test executable' }
    }
    $viewport = $null
    foreach ($round in $StartRound..($StartRound + $Rounds - 1)) {
        # Reverse alternate rounds to distribute first/last run effects.
        $order = $Modes.Clone()
        if ($round % 2 -eq 0) { [array]::Reverse($order) }
        foreach ($mode in $order) {
            $prefix = "$PWD\target\cost-$Site-$round-$mode"
            if (!$ReportOnly) {
                $info = [Diagnostics.ProcessStartInfo]::new($exe,'render_scroll_resize --ignored --nocapture')
                $info.UseShellExecute = $false
                $info.CreateNoWindow = $true
                $info.RedirectStandardOutput = $true
                $info.RedirectStandardError = $true
                $vars = $info.EnvironmentVariables
                foreach ($key in @($vars.Keys)) {
                    if ($key -like 'WISP_TEST_*') { $vars.Remove($key) }
                }
                $vars['WISP_TEST_SITE'] = $Site
                $vars['WISP_TEST_WIDE'] = '1'
                $vars['WISP_TEST_SEARCH_QUERY'] = '123'
                $vars['WISP_TEST_SCRIPT_COST'] = '1'
                switch ($mode) {
                    'full' {}
                    'baseline' { $vars['WISP_TEST_BASELINE'] = '1' }
                    'fallback' { $vars['WISP_TEST_FALLBACK'] = '1' }
                    default { $vars['WISP_TEST_SKIP_SCRIPT'] = $mode }
                }
                $p = [Diagnostics.Process]::Start($info)
                try {
                    $out = $p.StandardOutput.ReadToEndAsync()
                    $err = $p.StandardError.ReadToEndAsync()
                    if (!$p.WaitForExit(55000)) { $p.Kill(); throw "Timed out: $mode" }
                    $out.Result | Set-Content "$prefix.log" -Encoding UTF8
                    $err.Result | Set-Content "$prefix.err" -Encoding UTF8
                    if ($p.ExitCode) { throw "Failed: $prefix.err" }
                    Copy-Item -LiteralPath "target\$Site-before.png" -Destination "$prefix.png"
                } finally { $p.Dispose() }
            }
            $log = Get-Content "$prefix.log" -Encoding UTF8
            $flags = 'Scripts native_io=' + ($mode -ne 'fallback').ToString().ToLowerInvariant()
            foreach ($name in 'visibility','svg','containers','animations') {
                $flags += " $name=" + ($mode -ne $name -and $mode -ne 'baseline').ToString().ToLowerInvariant()
            }
            if ($log -cnotcontains $flags) { throw "Unexpected script configuration: $mode" }
            $line = $log | Where-Object { $_ -like 'Metrics *' } | Select-Object -Last 1
            $report = $line.Substring(8) | ConvertFrom-Json
            $valid = switch ($Site) {
                'github' { $report.heading }
                'youtube-home' {
                    # The node can exist while a hidden parent collapses its SVG.
                    $rows = @($report.icons.guide | Where-Object {
                        $_.row.box[2] -gt 0 -and $_.row.box[3] -gt 0 -and $_.paths -gt 0
                    })
                    $visible = @($rows | Where-Object {
                        $_.chain | Where-Object {
                            $_.tag -eq 'svg' -and $_.box[2] -gt 0 -and $_.box[3] -gt 0
                        }
                    })
                    $rows.Count -gt 0 -and $visible.Count -eq $rows.Count
                }
                'youtube' { $report.thumbs -gt 0 }
                'ratings' { $report.icons.clips.Count -gt 0 }
            }
            $size = ($report.layout.viewport -join 'x') + '@' + $report.dpr
            if (!$viewport) { $viewport = $size }
            if ($size -ne $viewport -or $report.ready -ne 'complete' -or !$report.marks.load) {
                throw "Unmatched page state: $mode $size $($report.ready)"
            }
            $rss = $log | Select-String '^RSS site sample ([\d.]+) MiB'
            $cache = $log | Select-String '^Components scripts .*"image-cache": (\d+)'
            [pscustomobject]@{
                Round=$round; Mode=$mode; Load_ms=$report.marks.load
                MaxDelay_ms=$report.marks.maxDelay; Late50=$report.marks.late50
                Samples=$report.marks.samples; Content=$valid
                RSS_MiB=$rss.Matches[0].Groups[1].Value
                Images_KiB=[math]::Round([double]$cache.Matches[0].Groups[1].Value / 1024)
                Errors=@($report.errors).Count
            }
        }
    }
} finally { Pop-Location }
