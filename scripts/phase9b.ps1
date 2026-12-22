param(
    [Parameter(Mandatory)][string]$DiagnosticExe,
    [ValidateSet('blank','static','images','motion','mixed','scroll')]
    [string[]]$Cases=@('mixed','motion','scroll','images')
)
$ErrorActionPreference='Stop'
$exe=(Get-Item -LiteralPath $DiagnosticExe).FullName
$root=Split-Path -Parent $PSScriptRoot
$out=(New-Item -ItemType Directory -Path "$root\target\9b-$(Get-Date -Format yyyyMMdd-HHmmss-fff)").FullName
Write-Output $out
$old=@{}
foreach ($name in 'LOCALAPPDATA','WISP_USER_SCRIPT','WISP_TEST_9A','WISP_TEST_UNBATCHED','Path') {
    $old[$name]=[Environment]::GetEnvironmentVariable($name)
}
try {
    $env:WISP_USER_SCRIPT=$null
    $env:Path="$root\target\release;$env:Path"
    $order=@('before','after')
    foreach ($mode in $Cases) {
        foreach ($variant in $order) {
            $env:LOCALAPPDATA=(New-Item -ItemType Directory -Path "$out\$mode-$variant").FullName
            $env:WISP_TEST_9A=$mode
            $env:WISP_TEST_UNBATCHED=if ($variant -eq 'before') {'1'} else {$null}
            $log="$out\$mode-$variant.log"
            $test=Start-Process -FilePath $exe -ArgumentList 'render_scroll_resize --ignored --nocapture' -WindowStyle Hidden -PassThru -RedirectStandardOutput $log -RedirectStandardError "$log.err"
            try {
                if (!$test.WaitForExit(40000)) {$test.Kill();throw 'Diagnostic timeout'}
                $test.WaitForExit()
                $line=Get-Content $log | Where-Object {$_ -like 'Phase9 *'}
                if (!$line -or ($null -ne $test.ExitCode -and $test.ExitCode -ne 0) -or !(Select-String -LiteralPath $log -SimpleMatch 'test result: ok. 1 passed' -Quiet)) {throw "Check $log.err"}
                $result=$line.Substring(7) | ConvertFrom-Json
                if ($result.scene -ne $mode -or $result.scheduling.batched -ne ($variant -eq 'after')) {throw "Unexpected diagnostic in $log"}
                Write-Output $line
            } finally { $test.Dispose() }
        }
        [array]::Reverse($order)
    }
} finally {
    foreach ($key in $old.Keys) { [Environment]::SetEnvironmentVariable($key,$old[$key]) }
}
