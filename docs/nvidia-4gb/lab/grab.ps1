# One captured frame of the parked scene (diagnostics build): every sun shadow tile program's counts, views and the shared tile buffer.
param([Parameter(Mandatory)][string]$Name, [string]$Set = 'StreamBudget=2000 MB', [string]$Extra = 'JAXE_FAST_COMPUTE_SHADERS=0908c3a85098c08c')
$folder = "$PSScriptRoot\cap-$Name"
New-Item -ItemType Directory -Force $folder | Out-Null
$programs = -split '191ecaed66eea3b1 ab5455fc6abb804f ce79e9eba7ae0348 d7db57731ada919b be6ce5d849d51127 922e1d0ee1e19a85 20b78ee12ecdb57d f133e35efed2a48a 65de113e23fa4fdd 466ec41d3f9d24c0 804b342cb4b9d1e9 56f3bf2d9388e5a7 31d703207b51549a fa0bd10a35bfef3c 240cb516c1af0bc3 b4b0427232707598 1d44a723bdebbf27 abd7a22106898c66'
$words = ':s0+480@s0+480.0&0*1#16384'
$dump = ($programs | ForEach-Object { if ($_ -in '191ecaed66eea3b1', '466ec41d3f9d24c0') { "$_$words" } else { $_ } }) -join ','
# The launcher clears every JAXE_ variable at launch: switches reach the game through Extra only.
& "$PSScriptRoot\look.ps1" -Name $Name -Set $Set -Extra "$Extra;JAXE_CAPTURE=$folder;JAXE_DUMP_DRAW_BYTES=$dump" -Count 4 -Wait 18 -Grab $folder
