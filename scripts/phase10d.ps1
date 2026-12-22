param(
    [Parameter(Mandatory)][string]$SystemExe,
    [Parameter(Mandatory)][string]$MimallocExe,
    [switch]$Reverse,
    [switch]$ImmediatePurge,
    [ValidateSet('lifecycle','mixed')][string[]]$Scenes = @('lifecycle','mixed')
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$bins = @{system=(Resolve-Path -LiteralPath $SystemExe).Path; mimalloc=(Resolve-Path -LiteralPath $MimallocExe).Path}
$out = (New-Item -ItemType Directory -Path "$root\target\10d-$(Get-Date -Format yyyyMMdd-HHmmssfff)").FullName
Write-Output $out
$order = @('system','mimalloc')
if ($Reverse) { [array]::Reverse($order) }
$old = @{}
$vars = @('Path','LOCALAPPDATA','WISP_TEST_9A','WISP_TEST_9G','WISP_TEST_10C','WISP_TEST_10D','MIMALLOC_PURGE_DELAY')
$vars += @(Get-ChildItem Env: | Where-Object { $_.Name -match '^(WISP_|MIMALLOC_)' } | Select-Object -ExpandProperty Name)
foreach ($key in $vars) { $old[$key] = [Environment]::GetEnvironmentVariable($key) }
try {
    foreach ($key in $old.Keys) {
        if ($key -match '^(WISP_|MIMALLOC_)') { [Environment]::SetEnvironmentVariable($key,$null) }
    }
    $env:Path = "$root\target\release;$env:Path"
    foreach ($scene in $Scenes) {
        $env:WISP_TEST_9G = if ($scene -eq 'lifecycle') { 'index' } else { $null }
        $env:WISP_TEST_9A = if ($scene -eq 'mixed') { 'mixed' } else { $null }
        $env:WISP_TEST_10C = if ($scene -eq 'mixed') { '1' } else { $null }
        foreach ($variant in $order) {
            $env:WISP_TEST_10D = $variant
            $env:MIMALLOC_PURGE_DELAY = if ($ImmediatePurge -and $variant -eq 'mimalloc') { '0' } else { $null }
            $env:LOCALAPPDATA = (New-Item -ItemType Directory -Path "$out\$scene-$variant").FullName
            $log = "$out\$scene-$variant.log"
            $p = Start-Process -FilePath $bins[$variant] -WorkingDirectory $root -WindowStyle Hidden -PassThru -ArgumentList 'render_scroll_resize --ignored --nocapture' -RedirectStandardOutput $log -RedirectStandardError "$log.err"
            try {
                # Windows PowerShell needs the process handle open to read ExitCode after exit.
                $null = $p.Handle
                if (!$p.WaitForExit(120000)) { $p.Kill(); throw "Timeout $log" }
                $p.WaitForExit()
                $lines = Get-Content -LiteralPath $log
                if ($p.ExitCode -ne 0 -or $lines -notcontains "10D allocator=$variant" -or !($lines -match '^test result: ok. 1 passed')) {
                    Get-Content -LiteralPath "$log.err" -Tail 8
                    throw "Invalid run (exit $($p.ExitCode)) $log"
                }
                $lines -match '^(10D |Memory |9G private_ws|Phase9 )'
            } finally { $p.Dispose() }
        }
    }
} finally {
    foreach ($key in $old.Keys) { [Environment]::SetEnvironmentVariable($key,$old[$key]) }
}
