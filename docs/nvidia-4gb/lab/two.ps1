# Parked picture tests in a row, one per entry of a plan file: @{ Name; Set; Extra; Keys; Hide; Put; Grab }.
# Hide names files of bin\shader-replace that are renamed away for that run (the translation draws in their place).
# Put names compiled shaders (paths from lab\) that stand in bin\shader-replace\nvidia for that run, as @{ '<hash>.<stage>.dxil' = 'dph\x.dxil' }. Grab=$true captures one parked frame into lab\cap-<Name>.
param([Parameter(Mandatory)][string]$Plan, [int]$Drive = 0, [int]$Hold = 0)
foreach ($i in (& ([scriptblock]::Create((Get-Content -Raw (Join-Path $PSScriptRoot $Plan)))))) {
    "== $($i.Name)"
    $hidden = @($i.Hide | Where-Object { $_ } | ForEach-Object { Get-Item -LiteralPath (Join-Path (Split-Path $PSScriptRoot) "bin\shader-replace\$_") })
    foreach ($h in $hidden) { Rename-Item -LiteralPath $h.FullName -NewName "$($h.Name).off" }
    $nv = Join-Path (Split-Path $PSScriptRoot) 'bin\shader-replace\nvidia'
    $put = @(if ($i.Put) { foreach ($k in $i.Put.Keys) { $to = Join-Path $nv $k; if (Test-Path $to) { throw "$k is already in nvidia" }; Copy-Item (Join-Path $PSScriptRoot $i.Put[$k]) $to; $to } })
    $cap = @{}; $capX = ''
    if ($i.Grab) { $cap.Grab = Join-Path $PSScriptRoot "cap-$($i.Name)"; New-Item -ItemType Directory -Force $cap.Grab | Out-Null; $capX = ";JAXE_CAPTURE=$($cap.Grab)" }
    try { & "$PSScriptRoot\look.ps1" -Name $i.Name -Set $i.Set -Extra ([string]$i.Extra + $capX) @cap -Keys ([string]$i['Keys']) -Drive $Drive -Hold $Hold }
    finally { foreach ($h in $hidden) { Rename-Item -LiteralPath "$($h.FullName).off" -NewName $h.Name }; foreach ($f in $put) { Remove-Item -LiteralPath $f } }
    Start-Sleep 3
}
