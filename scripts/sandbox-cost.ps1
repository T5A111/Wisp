# Memory, CPU and start of the real program with and without sandboxed pages.
# Opens the same public pages in a new empty profile each time. Ends only what it started.
param([int]$Settle = 12, [string[]]$Pages = @('https://zh.wikipedia.org/wiki/Rust', 'https://developer.mozilla.org/en-US/docs/Web/CSS/flex', 'https://github.com/rust-lang/rust', 'https://news.ycombinator.com/', 'https://www.mozilla.org/en-US/'))
$ErrorActionPreference = 'Stop'
$exe = (Resolve-Path "$PSScriptRoot\..\target\release\wisp.exe").Path
Add-Type -AssemblyName System.Windows.Forms
Add-Type -Namespace Wisp -Name Api -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr w, IntPtr after, int x, int y, int cx, int cy, uint flags);
[DllImport("advapi32.dll", SetLastError=true)] public static extern bool OpenProcessToken(IntPtr p, uint access, out IntPtr t);
[DllImport("advapi32.dll", SetLastError=true)] public static extern bool GetTokenInformation(IntPtr t, int kind, out int value, int size, out int need);
[DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
public static int Contained(IntPtr process) { IntPtr t; int v = -1, n; if (!OpenProcessToken(process, 8, out t)) return -1; GetTokenInformation(t, 29, out v, 4, out n); CloseHandle(t); return v; }
'@
$other = [Windows.Forms.Screen]::AllScreens | Where-Object { -not $_.Primary } | Select-Object -First 1
function Measure-Tree([int]$Id) {
    $all = Get-CimInstance Win32_Process -Filter "Name='wisp.exe'" | Where-Object { $_.ProcessId -eq $Id -or $_.ParentProcessId -eq $Id }
    $ids = $all.ProcessId
    $sizes = Get-CimInstance Win32_PerfRawData_PerfProc_Process | Where-Object { $_.IDProcess -in $ids }
    $processes = Get-Process -Id $ids
    [pscustomobject]@{
        Processes = $ids.Count
        PrivateWorkingMB = [math]::Round(($sizes | Measure-Object WorkingSetPrivate -Sum).Sum / 1MB)
        CommitMB = [math]::Round(($processes | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB)
        CpuSeconds = [math]::Round(($processes | ForEach-Object { $_.TotalProcessorTime.TotalSeconds } | Measure-Object -Sum).Sum, 1)
        Contained = @($processes | Where-Object { $_.Id -ne $Id -and [Wisp.Api]::Contained($_.Handle) -eq 1 }).Count
    }
}
foreach ($mode in 'normal', 'sandbox') {
    $data = Join-Path ([IO.Path]::GetTempPath()) "wisp-cost-$([guid]::NewGuid())"
    New-Item -ItemType Directory $data | Out-Null
    $env:WISP_DATA = $data
    if ($mode -eq 'sandbox') { $env:WISP_SANDBOX = '1' } else { Remove-Item Env:WISP_SANDBOX -ErrorAction Ignore }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $main = Start-Process $exe -ArgumentList $Pages[0] -PassThru
    try {
        while (-not $main.HasExited -and $main.MainWindowHandle -eq 0) { Start-Sleep -Milliseconds 20; $main.Refresh() }
        "$mode window after $($clock.ElapsedMilliseconds) ms"
        if ($other) { [void][Wisp.Api]::SetWindowPos($main.MainWindowHandle, 0, $other.Bounds.X + 80, $other.Bounds.Y + 60, 0, 0, 0x15) }
        Start-Sleep $Settle
        Measure-Tree $main.Id | Add-Member Pages 1 -PassThru | Format-Table | Out-String -Width 160
        foreach ($page in $Pages | Select-Object -Skip 1) { Start-Process $exe -ArgumentList $page -Wait; Start-Sleep 2 }
        Start-Sleep $Settle
        Measure-Tree $main.Id | Add-Member Pages $Pages.Count -PassThru | Format-Table | Out-String -Width 160
    } finally {
        if (-not $main.HasExited) { [void]$main.CloseMainWindow(); if (-not $main.WaitForExit(8000)) { "$mode did not close by itself"; $main.Kill() } }
        Remove-Item Env:WISP_DATA, Env:WISP_SANDBOX -ErrorAction Ignore
        Start-Sleep 1
        Remove-Item -Recurse -Force $data -ErrorAction Continue
    }
}
