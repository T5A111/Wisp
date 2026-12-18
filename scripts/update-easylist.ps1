# The EasyList authors https://easylist.to/pages/licence.html
$ErrorActionPreference = 'Stop'
$dir = Join-Path $env:LOCALAPPDATA Wisp
[void][IO.Directory]::CreateDirectory($dir)
$dest = Join-Path $dir easylist.txt
$temp = Join-Path $dir ([IO.Path]::GetRandomFileName())
try {
    Invoke-WebRequest -UseBasicParsing -Uri 'https://easylist.to/easylist/easylist.txt' -OutFile $temp -TimeoutSec 60
    $size = (Get-Item -LiteralPath $temp).Length
    if ($size -lt 100000 -or $size -gt 16777216) { throw 'Unexpected EasyList size' }
    $rules = [IO.File]::ReadAllText($temp,[Text.UTF8Encoding]::new($false,$true))
    if (!$rules.StartsWith('[Adblock Plus') -or [regex]::Matches($rules,'(?m)^\|\|').Count -lt 1000 -or !$rules.Contains('! Title: EasyList')) {
        throw 'Invalid EasyList response'
    }
    if ([IO.File]::Exists($dest)) {
        [IO.File]::Replace($temp,$dest,(Join-Path $dir easylist.previous))
    } else {
        [IO.File]::Move($temp,$dest)
    }
} finally {
    if ([IO.File]::Exists($temp)) { [IO.File]::Delete($temp) }
}
