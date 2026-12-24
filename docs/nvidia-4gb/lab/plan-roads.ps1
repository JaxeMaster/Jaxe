# Clear weather pinned in every run. 1: the fold in the build itself, the title's own pressure reserve only logged.
# 2: reserve at 12 %. 3: with memory saved. 4: with more texture upgrades a frame.
$w = 'JAXE_DRIVE_WEATHER=0;JAXE_WEATHER_FIX=0'
@{ Name = 'r100'; Set = 'StreamBudget=2000 MB'; Extra = "$w;JAXE_STREAM_RESERVE_PCT=100" }
@{ Name = 'r12'; Set = 'StreamBudget=2000 MB'; Extra = $w }
@{ Name = 'r12mem'; Set = 'StreamBudget=2000 MB'; Extra = "$w;JAXE_TEX_COMPACT=1;JAXE_KEEP_IN_FREE=0;JAXE_UPLOAD_RESERVE_MB=1024" }
@{ Name = 'r12up'; Set = 'StreamBudget=2000 MB'; Extra = "$w;JAXE_TEX_COMPACT=1;JAXE_KEEP_IN_FREE=0;JAXE_UPLOAD_RESERVE_MB=1024"; Keys = 'max_tex_upgrades_per_frame=20' }
