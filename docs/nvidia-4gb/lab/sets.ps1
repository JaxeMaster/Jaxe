# The tuned low-end set under test, one place for every run.
$TunedSet = 'Console=Series S;Resolution=720p;Upscaler=DLSS;UpscaleQuality=Performance;FrameRate=60;D_texture_detail=2 levels down;D_texture_streaming_quality=low;D_lod_scale=0.5;D_grass_lod=0.25;D_small_cull_threshold=4;D_directional_shadow_quality=low;D_reflection_quality=low;D_global_illumination_quality=medium;D_volumetrics_quality=low;D_particle_quality=low;D_hair_gpu_memory_budget=low;D_rt_directional_shadows=low;D_rt_dynamic_shadows=off;ShadowDistance=low;CrowdDensity=50%;TrafficDensity=50%'
$Demand = 'JAXE_LAZY_COMPUTE=1;JAXE_PRELOAD_THREADS=12;JAXE_BENCH_ON_DEMAND=1;JAXE_DRIVE_BOOT=1100'
# The switches every picture test uses until the launcher tier has them: the pool that loads the whole world, and the one Radeon shader that is right here.
$World = 'StreamBudget=2000 MB'
