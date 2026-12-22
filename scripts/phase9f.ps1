param(
    [Parameter(Mandatory)][string]$Before,
    [Parameter(Mandatory)][string]$After,
    [ValidateSet('tiles','images','mixed','scroll')][string[]]$Cases=@('tiles','images','mixed'),
    [switch]$Reverse
)
$ErrorActionPreference='Stop'
$root=Split-Path -Parent $PSScriptRoot
$out=(New-Item -ItemType Directory -Path "$root\target\9f-$(Get-Date -Format yyyyMMdd-HHmmssfff)").FullName
Write-Output $out
$old=@{}
foreach ($name in 'Path','LOCALAPPDATA','WISP_TEST_9A','WISP_TEST_9F','WISP_USER_SCRIPT','WISP_TEST_9E') {
    $old[$name]=[Environment]::GetEnvironmentVariable($name)
}
try {
    $env:Path="$root\target\release;$env:Path"
    $env:WISP_TEST_9F='1'
    $env:WISP_TEST_9E=$null
    $order=@('before','after')
    if ($Reverse) { [array]::Reverse($order) }
    foreach ($scene in $Cases) {
        $env:WISP_TEST_9A=if ($scene -eq 'tiles') {'images'} else {$scene}
        $env:WISP_USER_SCRIPT=if ($scene -eq 'tiles') {"$root\tests\phase9f.js"} else {$null}
        foreach ($variant in $order) {
            $exe=if ($variant -eq 'before') {$Before} else {$After}
            $env:LOCALAPPDATA=(New-Item -ItemType Directory -Path "$out\$scene-$variant").FullName
            $log="$out\$scene-$variant.log"
            $p=Start-Process -FilePath $exe -WindowStyle Hidden -ArgumentList 'render_scroll_resize --ignored --nocapture' -PassThru -RedirectStandardOutput $log -RedirectStandardError "$log.err"
            try {
                Start-Sleep -Seconds 5
                $rows=Get-Counter -Counter '\Process(*)\ID Process','\Process(*)\Working Set - Private' -SampleInterval 1 -MaxSamples 4 -ErrorAction SilentlyContinue | ForEach-Object {
                    $p.Refresh()
                    $s=$_.CounterSamples
                    $instance=$s | Where-Object {$_.Path -like '*\ID Process' -and $_.CookedValue -eq $p.Id} | Select-Object -First 1 -ExpandProperty InstanceName
                    $ws=$s | Where-Object {$_.InstanceName -eq $instance -and $_.Path -like '*\Working Set - Private' -and $_.Status -in 0,1} | Select-Object -First 1
                    if ($ws) {[pscustomobject]@{privateMiB=$ws.CookedValue/1MB;rssMiB=$p.WorkingSet64/1MB}}
                }
                if (!$p.WaitForExit(35000)) {$p.Kill();throw 'timeout'}
                $p.WaitForExit()
                $line=Get-Content $log | Where-Object {$_ -like 'Phase9 *'}
                if (!$line -or !(Select-String -LiteralPath $log -SimpleMatch 'test result: ok. 1 passed' -Quiet)) {throw "Check $log.err"}
                $result=$line.Substring(7) | ConvertFrom-Json
                if ($scene -eq 'tiles' -and !$result.page.pixelsOK) {throw "Tile mismatch in $log"}
                if (@($rows).Count -ne 4) {throw "Missing working set counters for $log"}
                $rows | ConvertTo-Json | Set-Content "$log.json"
                $private=[math]::Round(($rows | Measure-Object privateMiB -Average).Average,2)
                $rss=[math]::Round(($rows | Measure-Object rssMiB -Average).Average,2)
                "$scene $variant private=$private RSS=$rss p95=$($result.page.p95) draws=$($result.draws)"
                Get-Content $log | Where-Object {$_ -like '9F *'}
            } finally {$p.Dispose()}
        }
        [array]::Reverse($order)
    }
} finally {
    foreach ($key in $old.Keys) { [Environment]::SetEnvironmentVariable($key,$old[$key]) }
}
