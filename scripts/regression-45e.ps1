param([ValidateSet('github','youtube','youtube-home','ratings')]
      [string[]]$Sites = @('github','youtube','youtube-home','ratings'))

$previous = @{}
foreach ($name in 'WISP_TEST_WIDE','WISP_TEST_TOP','WISP_TEST_SEARCH_QUERY','WISP_TEST_ICON_AB') {
    $previous[$name] = [Environment]::GetEnvironmentVariable($name)
}
try {
    $env:WISP_TEST_WIDE = '1'
    $env:WISP_TEST_TOP = $null
    $env:WISP_TEST_ICON_AB = $null
    $env:WISP_TEST_SEARCH_QUERY = '123'
    $target = Join-Path $PSScriptRoot '..\target'
    $failed = @()
    foreach ($site in $Sites) {
        try {
            & "$PSScriptRoot\observer-site.ps1" -Site $site -Profile release | Out-Null
            $report = Get-Content "$target\$site-compat-release.json" -Raw -Encoding UTF8 | ConvertFrom-Json
            $log = Get-Content "$target\$site-before-release-trace.log"
            $rss = $log | Select-String '^RSS site sample ([\d.]+) MiB'
            if (!$rss) { throw 'Missing memory sample' }
            $fcp = foreach ($entry in $report.paint) {
                if ($entry[0] -eq 'first-contentful-paint') { $entry[1] }
            }
            [pscustomobject]@{
                Site = $site
                FCP_ms = $fcp
                DOM_ms = $report.marks.DOMContentLoaded
                Load_ms = $report.marks.load
                MaxDelay_ms = $report.marks.maxDelay
                RSS_MiB = $rss.Matches[0].Groups[1].Value
                State = $report.ready
                Thumbnails = $report.thumbs
            }
        } catch {
            $failed += $site
            Write-Warning "$site - $_"
        }
    }
    if ($failed.Count) { throw "Failed checks: $($failed -join ', ')" }
} finally {
    foreach ($name in $previous.Keys) {
        [Environment]::SetEnvironmentVariable($name, $previous[$name], 'Process')
    }
}
