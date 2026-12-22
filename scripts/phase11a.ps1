param([string[]]$Site, [switch]$Late)
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    . "$PSScriptRoot/dev-env.ps1"
    $sites = @(Get-Content tests/daily11a.tsv -Encoding UTF8 | ForEach-Object { ($_ -split "\t")[0] })
    if ($Site) {
        foreach ($id in $Site) { if ($id -cnotin $sites) { throw "Unknown site $id" } }
        $sites = $Site
    }
    $artifacts = cargo test --release --locked --offline --bin wisp --no-run --message-format=json
    if ($LASTEXITCODE) { throw 'Test build failed' }
    $exe = $artifacts | ConvertFrom-Json | Where-Object {
        $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'wisp' -and $_.executable
    } | Select-Object -ExpandProperty executable -Last 1
    if (!$exe) { throw 'No test executable' }
    $failed = @()
    foreach ($id in $sites) {
        $base = "$PWD/target/daily-$id"
        $info = [Diagnostics.ProcessStartInfo]::new($exe, 'daily_site_11a --ignored --nocapture')
        $info.WorkingDirectory = "$PWD"
        $info.UseShellExecute = $false
        $info.CreateNoWindow = $true
        $info.RedirectStandardOutput = $true
        $info.RedirectStandardError = $true
        $info.StandardOutputEncoding = [Text.Encoding]::UTF8
        foreach ($key in @($info.EnvironmentVariables.Keys)) {
            if ($key -like 'WISP_*') { $info.EnvironmentVariables.Remove($key) }
        }
        $info.EnvironmentVariables['WISP_TEST_DAILY'] = $id
        if ($Late) {
            $base += '-late'
            $info.EnvironmentVariables['WISP_TEST_DAILY_LATE'] = '1'
        }
        $p = [Diagnostics.Process]::Start($info)
        try {
            $stdout = $p.StandardOutput.ReadToEndAsync()
            $stderr = $p.StandardError.ReadToEndAsync()
            $timer = [Diagnostics.Stopwatch]::StartNew()
            while (!$p.WaitForExit(250)) {
                $p.Refresh()
                if ($p.HasExited) { break }
                if ($timer.Elapsed.TotalSeconds -gt 35 -or $p.WorkingSet64 -gt 3GB) {
                    $p.Kill()
                    $p.WaitForExit()
                    break
                }
            }
            $stdout.Result, $stderr.Result | Set-Content "$base.log" -Encoding UTF8
            $line = $stdout.Result -split "\r?\n" | Where-Object { $_ -match '^Daily ' } | Select-Object -Last 1
            if ($p.ExitCode -ne 0 -or !$line) {
                $failed += $id
                $result = @{id=$id; error="probe failed"; exit=$p.ExitCode} | ConvertTo-Json -Compress
            } else {
                $result = $line.Substring(6)
            }
            $result | Set-Content "$base.json" -Encoding UTF8
            Write-Output $result
        } finally { $p.Dispose() }
    }
    if ($failed.Count) { throw "Failed probes: $failed" }
} finally { Pop-Location }
