# The title's whole pool kept, the layer's own emergency drop of two levels off (JAXE_MEMORY_AUTO=0). Its own fit picks which textures stay sharp (full detail asked), within smaller texture categories.
$w = 'JAXE_DRIVE_WEATHER=0;JAXE_WEATHER_FIX=0;JAXE_TEX_COMPACT=1;JAXE_KEEP_IN_FREE=0;JAXE_UPLOAD_RESERVE_MB=1024;JAXE_STREAM_KEEP_TOTAL=1;JAXE_MEMORY_AUTO=0'
@{ Name = 'fit1200'; Set = 'StreamBudget=1200 MB;D_texture_detail=full'; Extra = $w; Keys = 'max_tex_upgrades_per_frame=20' }
@{ Name = 'fit2000'; Set = 'StreamBudget=2000 MB;D_texture_detail=full'; Extra = $w; Keys = 'max_tex_upgrades_per_frame=20' }
