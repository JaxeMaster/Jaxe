# The build with the full fold list, the parked pairs, the split multiply-adds, 1 MB geometry chunks and the fed heap at high priority.
# 1: as r12up. 2: the title's whole pool kept, only its texture categories cut. 3: textures one level down instead of two.
$w = 'JAXE_DRIVE_WEATHER=0;JAXE_WEATHER_FIX=0;JAXE_TEX_COMPACT=1;JAXE_KEEP_IN_FREE=0;JAXE_UPLOAD_RESERVE_MB=1024'
@{ Name = 'gas'; Set = 'StreamBudget=2000 MB'; Extra = $w; Keys = 'max_tex_upgrades_per_frame=20' }
@{ Name = 'keep'; Set = 'StreamBudget=2000 MB'; Extra = "$w;JAXE_STREAM_KEEP_TOTAL=1"; Keys = 'max_tex_upgrades_per_frame=20' }
@{ Name = 'keep1'; Set = 'StreamBudget=2000 MB;D_texture_detail=1 level down'; Extra = "$w;JAXE_STREAM_KEEP_TOTAL=1"; Keys = 'max_tex_upgrades_per_frame=20' }
