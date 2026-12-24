# The published state, started twice: the first start makes every pipeline anew (their names changed), the second one loads them.
$w = 'JAXE_DRIVE_WEATHER=0;JAXE_WEATHER_FIX=0;JAXE_TEX_COMPACT=1;JAXE_KEEP_IN_FREE=0;JAXE_UPLOAD_RESERVE_MB=1024;JAXE_STREAM_KEEP_TOTAL=1'
@{ Name = 'check1'; Set = 'StreamBudget=2000 MB'; Extra = $w; Keys = 'max_tex_upgrades_per_frame=20' }
@{ Name = 'check2'; Set = 'StreamBudget=2000 MB'; Extra = $w; Keys = 'max_tex_upgrades_per_frame=20' }
