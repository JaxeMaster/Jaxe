# Run the real scorer against a synthetic lap without touching running games.
$ErrorActionPreference = 'Stop'
$root = Join-Path ([IO.Path]::GetTempPath()) ('jaxe-ab-' + [guid]::NewGuid())
$logs = New-Item -ItemType Directory -Path (Join-Path $root 'logs') -Force
$compare = Join-Path $PSScriptRoot 'compare_perf.ps1'
$output = Join-Path $root 'report.md'
function Get-Process { return }
function Stop-Process {}
function Start-Sleep {}
$oldCulture = [Threading.Thread]::CurrentThread.CurrentCulture
try {
    $paths = foreach ($fps in 50, 90, 60, 75) {
        $path = Join-Path $root "$fps.txt"
        @("FPS average: $fps", '1% low: 0', '0x1% low: 1', 'VRAM: 7junk', 'frame time ms: average: 16.5') |
            Set-Content -LiteralPath $path
        $path
    }
    & $compare -A $paths[0..2] -B $paths[1..2] -Out $output
    $report = Get-Content -LiteralPath $output -Raw
    foreach ($row in '| FPS | 60.00 | 75.00 | +25.0% |', '| Low1 | 0.00 | 0.00 | n/a |',
        '| Low01 | n/a | n/a | n/a |', '| VRAM | n/a | n/a | n/a |', '| FrameMs | 16.50 | 16.50 | 0.0% |') {
        if (!$report.Contains($row)) { throw "Expected $row in $report" }
    }
    'VRAM: 1..2', 'card busy: 80%', '0.1% low: 24' | Set-Content -LiteralPath $paths[3]
    $run = '20261229-010203-' + [guid]::NewGuid().ToString('N')
    $lap = New-Item -ItemType Directory -Path (Join-Path $logs.FullName "bench-$run")
    'lap 1 start unix=100.0', 'viewport check pass tracked=195 samples=195', 'fly: finished unix=125.0' |
        Set-Content (Join-Path $lap.FullName 'tp-log.txt')
    'done' | Set-Content (Join-Path $lap.FullName 'done.txt')
    $rows = foreach ($s in 100..125) { "$($s * 1000),48.5,23,80,10,5" }
    $header = 'unix_ms,fps,present_p99_ms,process_cpu_pct,preparing_ms,gpu_wait_ms'
    $csv = Join-Path $logs.FullName "perf-$run.csv"
    $watch = "$PSScriptRoot\..\release\bench-watch.ps1"
    foreach ($case in 'missing', 'lost', 'focused') {
        $samples = if ($case -eq 'missing') { @($header) + $rows }
        else {
            "$header,window_foreground"
            foreach ($row in $rows) {
                if ($case -eq 'lost' -and $row.StartsWith('109000,')) { "$row,0" } else { "$row,1" }
            }
        }
        $samples | Set-Content -LiteralPath $csv
        if ($case -eq 'focused') { break }
        & $watch -Root $root -Dir $lap.FullName -Quiet
        $result = Get-Content -LiteralPath (Join-Path $lap.FullName 'result.txt') -Raw
        $bad = if ($case -eq 'lost') { 1 } else { 26 }
        if ($result -notmatch "focus lost or unverified in $bad of 26 samples" -or $result -match 'avg [0-9]') {
            throw "Scored invalid focus samples ($case)"
        }
    }
    [Threading.Thread]::CurrentThread.CurrentCulture = [cultureinfo]'de-DE'
    & $watch -Root $root -Dir $lap.FullName -Quiet
    & $compare -A (Join-Path $lap.FullName 'result.txt') -B $paths[3] -Out $output
    $report = Get-Content -LiteralPath $output -Raw
    foreach ($row in "- bench-$run/result.txt", '| FPS | 48.50 | n/a | n/a |', '| Low1 | 48.50 | n/a | n/a |',
        '| Low01 | n/a | 24.00 | n/a |', '| GPU | n/a | 80.00 | n/a |', '| VRAM | n/a | n/a | n/a |') {
        if (!$report.Contains($row)) { throw "Expected $row in $report" }
    }
    'avg 1.234,5 fps | 1% low ? | 5% low 40,0 |' | Set-Content -LiteralPath $paths[0]
    'avg n/a fps | 1% low 33,1 | 5% low 35,1 |' | Set-Content -LiteralPath $paths[1]
    & $compare -A $paths[0] -B $paths[1] -Out $output
    $report = Get-Content -LiteralPath $output -Raw
    foreach ($row in '| FPS | 1234.50 | n/a | n/a |', '| Low1 | n/a | 33.10 | n/a |') {
        if (!$report.Contains($row)) { throw "Expected $row in $report" }
    }
    'avg 1,234,5 fps | 1% low 9.0 |' | Set-Content -LiteralPath $paths[0]
    'avg 72.3 fps | 1% low 8.999.9 |' | Set-Content -LiteralPath $paths[1]
    & $compare -A $paths[0] -B $paths[1] -Out $output
    $report = Get-Content -LiteralPath $output -Raw
    foreach ($row in '| FPS | n/a | 72.30 | n/a |', '| Low1 | 9.00 | n/a | n/a |') {
        if (!$report.Contains($row)) { throw "Expected $row in $report" }
    }
    $original = Get-Content -LiteralPath $paths[0] -Raw
    $refused = $false
    try { & $compare -A $paths[0] -B $paths[1] -Out $paths[0] }
    catch { $refused = $_.Exception.Message -like 'Choose a report path*' }
    if (!$refused -or (Get-Content -LiteralPath $paths[0] -Raw) -cne $original) {
        throw 'Output must not overwrite an input summary'
    }
    'Comparison checks passed'
} finally {
    [Threading.Thread]::CurrentThread.CurrentCulture = $oldCulture
    if ((Split-Path -Leaf $root) -match '^jaxe-ab-[0-9a-f-]{36}$' -and
        (Split-Path -Parent $root) -eq [IO.Path]::GetTempPath().TrimEnd('\','/')) {
        [IO.Directory]::Delete($root, $true)
    }
}
