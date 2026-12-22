param(
    [ValidateSet('blank','static','images','motion','mixed','scroll')]
    [string[]]$Cases = @('blank','static','images','motion','mixed','scroll'),
    [ValidateRange(3,60)][int]$Seconds=8,
    [ValidateRange(1,10)][int]$Rounds=1,
    [switch]$Candidate,
    [string]$DiagnosticExe
)
$ErrorActionPreference='Stop'
$root=Split-Path -Parent $PSScriptRoot
$folder=if ($Candidate) { 'release' } else { 'phase9\8E-4' }
$exe=(Get-Item -LiteralPath "$root\target\$folder\wisp.exe").FullName
$hash=(Get-FileHash -LiteralPath $exe).Hash
if (!$Candidate -and $hash -ne '001AA2106AF87CCEDCCFEFDCC182B707ECC7F539E59CA64DA5281382A768C733') {
    throw 'Unexpected baseline executable'
}
$fixture="$root\tests\phase9a.html"
$bytes=[IO.File]::ReadAllBytes($fixture)
$out=New-Item -ItemType Directory -Path "$root\target\phase9\run-$([guid]::NewGuid())"
Write-Output $out.FullName
$cores=[Environment]::ProcessorCount
$meta=@{exe=$hash; fixture=(Get-FileHash $fixture).Hash; seconds=$Seconds; rounds=$Rounds; cores=$cores; os=[Environment]::OSVersion.VersionString}
if ($DiagnosticExe) {
    $DiagnosticExe=(Get-Item -LiteralPath $DiagnosticExe).FullName
    $meta.diagnostic=(Get-FileHash -LiteralPath $DiagnosticExe).Hash
}
$meta.cases=$Cases
$meta | ConvertTo-Json | Set-Content "$out\meta.json" -Encoding UTF8
function Get-Median9($Data) {
    $a=@($Data | Where-Object { $null -ne $_ } | Sort-Object)
    if (!$a.Count) {return $null}
    [math]::Round(($a[[math]::Floor(($a.Count-1)/2)]+$a[[math]::Floor($a.Count/2)])/2,2)
}
function Get-Gpu9($Counters,$Pattern,$Divisor) {
    $v=@($Counters | Where-Object { $_.Path -like $Pattern -and $_.Status -in 0,1 })
    if (!$v.Count) {return $null}
    [math]::Round(($v | Measure-Object CookedValue -Maximum).Maximum/$Divisor,3)
}
function Measure-Wisp9($Mode,$Round) {
    $arg='data:text/html;charset=utf-8;base64,'+[Convert]::ToBase64String($bytes)+'#'+$Mode
    $clock=[Diagnostics.Stopwatch]::StartNew()
    $app=Start-Process -FilePath $exe -ArgumentList $arg -WindowStyle Hidden -PassThru
    try {
        do {
            Start-Sleep -Milliseconds 50
            $app.Refresh()
            if ($app.HasExited -or $clock.Elapsed.TotalSeconds -gt 30) {throw "No ready signal for $Mode"}
        } until ($app.MainWindowTitle -like "P9-$Mode-*")
        $ready=$clock.ElapsedMilliseconds
        $title=$app.MainWindowTitle.Split(' ')[0]
        Start-Sleep -Seconds 3
        $paths=@('\Process(wisp*)\ID Process','\Process(wisp*)\Working Set - Private',
            '\GPU Engine(*)\Utilization Percentage','\GPU Process Memory(*)\Dedicated Usage','\GPU Process Memory(*)\Shared Usage')
        $previous=$null
        $rows=@(Get-Counter -Counter $paths -SampleInterval 1 -MaxSamples ($Seconds+1) -ErrorAction SilentlyContinue | ForEach-Object {
            $app.Refresh()
            if ($app.HasExited -or $app.MainWindowTitle.Split(' ')[0] -ne $title) {throw "$Mode exited or changed size"}
            $now=$clock.Elapsed.TotalSeconds
            $cpu=$app.TotalProcessorTime.TotalSeconds
            $samples=$_.CounterSamples
            if ($null -ne $previous) {
                $instance=$samples | Where-Object {$_.Path -like '*\ID Process' -and $_.CookedValue -eq $app.Id} | Select-Object -First 1 -ExpandProperty InstanceName
                $ws=$samples | Where-Object {$_.InstanceName -eq $instance -and $_.Path -like '*\Working Set - Private'} | Select-Object -First 1
                $gpu=@($samples | Where-Object {$_.InstanceName -like "pid_$($app.Id)_*"})
                [pscustomobject]@{
                    elapsed=[math]::Round($now,3)
                    CPU=[math]::Round(100*($cpu-$previous.cpu)/($now-$previous.time)/$cores,3)
                    PrivateWS=$(if ($ws){[math]::Round($ws.CookedValue/1MB,2)})
                    RSS=[math]::Round($app.WorkingSet64/1MB,2)
                    Private=[math]::Round($app.PrivateMemorySize64/1MB,2)
                    GPU=Get-Gpu9 $gpu '*\Utilization Percentage' 1
                    Dedicated=Get-Gpu9 $gpu '*\Dedicated Usage' 1MB
                    Shared=Get-Gpu9 $gpu '*\Shared Usage' 1MB
                }
            }
            $previous=@{cpu=$cpu;time=$now}
        })
        if ($rows.Count -ne $Seconds) {throw "Counter sample count $($rows.Count)"}
        $rows | ConvertTo-Json | Set-Content "$out\$Round-$Mode.json" -Encoding UTF8
        $result=[ordered]@{round=$Round;scene=$Mode;title=$title;readyMs=$ready}
        foreach($key in 'CPU','PrivateWS','RSS','Private','GPU','Dedicated','Shared') {
            $result[$key]=Get-Median9 $rows.$key
        }
        [pscustomobject]$result | Export-Csv "$out\summary.csv" -NoTypeInformation -Append
        [pscustomobject]$result | ConvertTo-Json -Compress
    } finally {
        if (!$app.HasExited -and (!$app.CloseMainWindow() -or !$app.WaitForExit(10000))) {
            $app.Kill()
            throw "Test process did not shut down normally for $Mode"
        }
        $app.Dispose()
    }
}
$old=@{}
foreach ($name in 'LOCALAPPDATA','WISP_USER_SCRIPT','WISP_TEST_9A','Path') {
    $old[$name]=[Environment]::GetEnvironmentVariable($name)
}
try {
    $env:WISP_USER_SCRIPT=$null
    $env:Path="$(Split-Path -Parent $exe);$env:Path"
    foreach ($round in 1..$Rounds) {
        foreach ($mode in $Cases) {
            $env:LOCALAPPDATA=(New-Item -ItemType Directory -Path "$out\$round-$mode").FullName
            Measure-Wisp9 $mode $round
            if ($DiagnosticExe) {
                $env:WISP_TEST_9A=$mode
                $log="$out\$round-$mode.log"
                $test=Start-Process -FilePath $DiagnosticExe -ArgumentList 'render_scroll_resize --ignored --nocapture' -WindowStyle Hidden -PassThru -RedirectStandardOutput $log -RedirectStandardError "$log.err"
                if (!$test.WaitForExit(40000)) {$test.Kill();throw 'Diagnostic timeout'}
                if (!(Select-String -LiteralPath $log -SimpleMatch 'test result: ok. 1 passed' -Quiet)) {throw "Check $log.err"}
                Get-Content $log | Where-Object {$_ -like 'Phase9 *'}
                $test.Dispose()
                $env:WISP_TEST_9A=$null
            }
        }
    }
} finally {
    foreach ($key in $old.Keys) { [Environment]::SetEnvironmentVariable($key,$old[$key]) }
}
