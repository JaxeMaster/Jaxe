# Tests of agent cpu, most valuable first: one change per entry against cpu-base, on the base of entry gas in plan-keep.ps1.
# Run: quiet.ps1 two.ps1 -Plan plan-cpu.ps1 -Drive 12     cpu-base2 shows the drift by heat.
# cpu-rt0amb needs a build with out\cpu\5-light-stand-in-for-ray-tracing-off.patch (else it equals cpu-rt0); cpu-floor and cpu-sleep0 need patches 4 and 3.
# cpu-diag, cpu-times and cpu-prof only show where time goes; their frame rates do not count.
$w = 'JAXE_DRIVE_WEATHER=0;JAXE_WEATHER_FIX=0;JAXE_TEX_COMPACT=1;JAXE_KEEP_IN_FREE=0;JAXE_UPLOAD_RESERVE_MB=1024'
$s = 'StreamBudget=2000 MB'; $k = 'max_tex_upgrades_per_frame=20'
@{ Name = 'cpu-base'; Set = $s; Extra = $w; Keys = $k }
@{ Name = 'cpu-rt0'; Set = $s; Extra = "$w;JAXE_RT=off"; Keys = $k }
@{ Name = 'cpu-rt0amb'; Set = $s; Extra = "$w;JAXE_RT=off;JAXE_AMBIENT=0.8"; Keys = $k }
@{ Name = 'cpu-gilow'; Set = "$s;D_global_illumination_quality=low"; Extra = $w; Keys = $k }
@{ Name = 'cpu-base2'; Set = $s; Extra = $w; Keys = $k }
@{ Name = 'cpu-recprio'; Set = $s; Extra = "$w;JAXE_RECORD_PRIORITY=1"; Keys = $k }
@{ Name = 'cpu-floor'; Set = $s; Extra = "$w;JAXE_TITLE_PRIO_FLOOR=1"; Keys = $k }
@{ Name = 'cpu-sleep0'; Set = $s; Extra = "$w;JAXE_REFLEX_SLEEP=0"; Keys = $k }
@{ Name = 'cpu-dsprio'; Set = $s; Extra = "$w;JAXE_DSTORAGE_PRIORITY=1"; Keys = $k }
@{ Name = 'cpu-nospin'; Set = $s; Extra = "$w;JAXE_WAIT_SPIN_US=0"; Keys = $k }
@{ Name = 'cpu-diag'; Set = $s; Extra = "$w;JAXE_LOG=info,jaxe_gpu::reflex=debug,jaxe_gpu::pager=debug;JAXE_CARD_CLOCK=1"; Keys = $k }
@{ Name = 'cpu-times'; Set = $s; Extra = "$w;JAXE_CARD_TIMES=1"; Keys = $k }
@{ Name = 'cpu-prof'; Set = $s; Extra = "$w;JAXE_CPU_PROFILE=1"; Keys = $k }
