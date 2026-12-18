# Run with Windows PowerShell or pwsh. Only the packaging functions are loaded.
$ErrorActionPreference = 'Stop'
$source = (Resolve-Path "$PSScriptRoot\..\release\jaxe.ps1").Path
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile($source, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
$functions = 'New-LogBundle','Protect-ReportText','Read-ReportTail','Copy-LocalReportLog','Get-CrashHeadline'
$ast.FindAll({param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -in $functions}, $true) |
    ForEach-Object { . ([scriptblock]::Create($_.Extent.Text)) }
$Root = Join-Path $env:TEMP ([guid]::NewGuid().ToString())
$oldTemp = $env:TEMP
$oldName = $env:USERNAME
$TitleId = $null
$choices = $null
New-Item -ItemType Directory "$Root\logs" | Out-Null
try {
    $env:TEMP = $Root
    $env:USERNAME = 'ExampleTester'
    $path = "$Root\logs\run-test.log.err"
    $tail = " device removed ExampleTester 192.0.2.1 $env:COMPUTERNAME"
    [IO.File]::WriteAllText($path, $tail, [Text.Encoding]::Unicode)
    $small = Read-ReportTail $path 30000
    if ($small -notlike '*device removed user <ip> pc*') { throw 'UTF-16 or redaction failed' }
    $stream = [IO.File]::Create($path)
    try {
        $block = [Text.Encoding]::ASCII.GetBytes(('x' * 65530) + 'EXAMPLETESTER' + ('y' * 65529))
        for ($i = 0; $i -lt 576; $i++) { $stream.Write($block, 0, $block.Length) }
        $bytes = [Text.Encoding]::UTF8.GetBytes("`n" + $tail)
        $stream.Write($bytes, 0, $bytes.Length)
    } finally { $stream.Dispose() }
    if ((Get-CrashHeadline).Summary -notlike 'device removed user <ip> pc*') { throw 'Headline failed' }
    # Unsupported zip entries cause the relay to reject the whole report.
    [IO.File]::WriteAllText("$Root\logs\extra.json", '{}')
    [IO.File]::WriteAllText("$Root\logs\run-[copy].log", 'extra')
    foreach ($cap in 0,400000,120000,30000) {
        $zip = New-LogBundle $cap
        $archive = [IO.Compression.ZipFile]::OpenRead($zip)
        try {
            foreach ($name in 'extra.json','run-[copy].log') {
                if ([bool]$archive.GetEntry($name) -ne ($cap -eq 0)) { throw "Wrong bundle for $name at cap $cap" }
            }
            $entry = $archive.GetEntry('run-test.log.err')
            $reader = [IO.StreamReader]::new($entry.Open())
            try {
                if ($cap) {
                    if ($entry.Length -gt $cap + 64) { throw 'Oversized tail' }
                    $text = $reader.ReadToEnd()
                    if ($text -match 'ExampleTester' -or $text -notlike '*device removed user <ip> pc') { throw 'Remote redaction failed' }
                } else {
                    $expected = ('x' * 65530) + 'user' + ('y' * 65529)
                    $buf = [char[]]::new($expected.Length)
                    for ($i = 0; $i -lt 576; $i++) {
                        if ($reader.ReadBlock($buf,0,$buf.Length) -ne $buf.Length -or [string]::new($buf) -cne $expected) { throw "Local block $i changed" }
                    }
                    if ($reader.ReadToEnd() -cne ("`n" + $tail.Replace('ExampleTester','user'))) { throw 'Local end changed' }
                }
            } finally { $reader.Dispose() }
        } finally { $archive.Dispose() }
        Write-Output "PASS cap $cap"
    }
} finally {
    $env:USERNAME = $oldName
    $env:TEMP = $oldTemp
    if ((Resolve-Path $Root).Path -eq $Root -and (Split-Path $Root -Leaf) -match '^[0-9a-f-]{36}$') {
        Remove-Item -LiteralPath $Root -Recurse -Force
    }
}
