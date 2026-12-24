# Sampler order fix: its first start makes the pipelines anew, the second one loads them (order2), order0 is the old way with the old pipelines.
# order1 also tries smaller texture categories with the title's own choice of detail; its speed does not count.
$w = 'JAXE_DRIVE_WEATHER=0;JAXE_WEATHER_FIX=0;JAXE_TEX_COMPACT=1;JAXE_KEEP_IN_FREE=0;JAXE_UPLOAD_RESERVE_MB=1024;JAXE_STREAM_KEEP_TOTAL=1'
@{ Name = 'order1'; Set = 'StreamBudget=1200 MB;D_texture_detail=full'; Extra = "$w;JAXE_MEMORY_AUTO=0"; Keys = 'max_tex_upgrades_per_frame=20' }
@{ Name = 'order2'; Set = 'StreamBudget=2000 MB'; Extra = $w; Keys = 'max_tex_upgrades_per_frame=20' }
@{ Name = 'order0'; Set = 'StreamBudget=2000 MB'; Extra = "$w;JAXE_SAMPLER_ORDER=0"; Keys = 'max_tex_upgrades_per_frame=20' }
