# Thank you

To everyone who shared a fix, published their research or dug through a crash with us, thank you. Here’s where your work shows up in Jaxe.

[Gameplay and controls](#gameplay-and-controls) · [Graphics](#graphics) · [Hardware support](#hardware-support) · [Streaming and scheduling](#streaming-and-scheduling) · [Research](#research) · [Mods and tools](#mods-and-tools) · [Libraries](#libraries)

## Gameplay and controls

| Thanks to | What Jaxe learned or adapted |
| --- | --- |
| The keyboard player in [#580](https://github.com/JaxeMaster/Jaxe/issues/580) | Suggested starting Light RT at 25% for the mechanic’s repair. |
| EngineHook authors and the Mandy team | Jaxe adapted EngineHook’s [gameplay script fixes and timing rules](https://github.com/JaxeMaster/Jaxe/pull/1070) for missions, dialogue and controls. Mandy informed which fixes to apply and how to report them. |
| ReVIctory contributors, especially Zalthor, zeex64 and SovietBearz0r | [Controller audio and timed comparisons](https://github.com/JaxeMaster/Jaxe/pull/783). zeex64 also contributed live button prompts and worked with SovietBearz0r on [game audio capture](https://github.com/JaxeMaster/Jaxe/pull/476). |
| ReVIctory and ScarlettPort | [Importing story saves](https://github.com/JaxeMaster/Jaxe/pull/783) from another platform. |
| KetcappDev, Enlil, kGierek, sov87 and the VODKA and VODKA-RDNA teams | [Free-roam rain](apps/jaxe/src/rain.rs) builds on the [Larp Universal Rain Fix](https://github.com/KetcappDev/Larp-Universal-Rain-Fix). sov87’s [larp-weather-fix](https://github.com/sov87/larp-weather-fix) supplied the [weather and season changes](apps/jaxe/src/weather.rs). |
| SavageCore, JiggsNephron and letilav0 | [Story Quicksave](https://github.com/SavageCore/larp-quicksave) and gameplay checks from [rotating-quicksave](https://github.com/JiggsNephron/rotating-quicksave) and [VISE](https://github.com/letilav0/VISE). |
| Coroq and gamingwithhomie, with iTwiixZ and Sinkleberg | [Coroq’s save discovery rules](https://github.com/JaxeMaster/Jaxe/pull/1041) and LARP’s [save completion fix](https://github.com/JaxeMaster/Jaxe/pull/1038). iTwiixZ and Sinkleberg found the gap during device loss. |
| gamingwithhomie, Triv89, OreoFR of Mandy, PengVIn and wingvindev’s WingVIn | LARP’s fixes for [audio updates](https://github.com/JaxeMaster/Jaxe/pull/869), [script cleanup](https://github.com/JaxeMaster/Jaxe/pull/1057) and [worker shutdown](https://github.com/JaxeMaster/Jaxe/pull/1058). |
| 7amoody1985, FrozenGlx and marquezini | [DualSense features](https://github.com/JaxeMaster/Jaxe/releases/tag/v2026.12.10.1), [Steam Controller support](https://github.com/JaxeMaster/Jaxe/releases/tag/v2026.12.15.1) and DualShock 4 input and rumble from [FrancescoGelosoEterea’s VIscosity](https://github.com/FrancescoGelosoEterea/VIscosity). |
| Strykus and the VODKA team | [Drilling a safe](crates/jaxe-hle/src/drillhook.rs) with gradual trigger input, plus [aircraft controls](https://github.com/JaxeMaster/Jaxe/pull/432). |
| Kal0s-design | [Mouse wheel timing](https://github.com/JaxeMaster/Jaxe/pull/1045) from VODKA. |
| PicaroDL, Selene0623 and HukeGIT | [VI-Ultrawide](https://github.com/outcome/VI-Ultrawide) supplies the display, HUD and menu patches. Selene0623 diagnosed the framing issue and [ViceWide](https://github.com/HukeGIT/ViceWide) inspired [camera settings](https://github.com/JaxeMaster/Jaxe/pull/877). |
| Hufflez, Panzanella’s PengVIn and Wellearned’s VIne-xmem | Hufflez identified the [PS5 Pro preset selector](https://github.com/JaxeMaster/Jaxe/pull/431). Both projects documented it. |
| iceboerg00’s LARP-AMD and SAS | [Population controls and the camera turn limit](crates/jaxe-game/src/hooks.rs). |
| sneakyacer and DexterZoo | sneakyacer’s [jaxe+ launcher](https://github.com/JaxeMaster/Jaxe/releases/tag/v2026.12.09.3) and DexterZoo’s [in-game settings menu](https://github.com/JaxeMaster/Jaxe/releases/tag/v2026.12.10.1). |
| Guru#3934 and Nitro112 | Guru’s Radeon reticle fix and Nitro112’s [audio crackle settings](https://github.com/JaxeMaster/Jaxe/releases/tag/v2026.12.14.1). |

## Graphics

| Thanks to | What Jaxe learned or adapted |
| --- | --- |
| E1kka, gamingwithhomie, vanya890 and PandaChanMan | [Cube array sampling for light profiles](https://github.com/JaxeMaster/Jaxe/pull/1034) builds on [LARP #1388](https://git.larpcity.xyz/larpcity/larp/pulls/1388). PandaChanMan identified the cause. |
| AMD GPUOpen | The [FSR integration guide](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/blob/v2.4.0/Kits/FidelityFX/docs/techniques/super-resolution-upscaler.md) helped us check motion vector units for tracking headlight glow. |
| Qempie and the Hustler AMD team | Their [investigation of pulsing lights after bloom downsampling](https://git.gtahub.st/Macko/hustler-amd/commit/2c18bfe3cc717221fe07706c5f5397eb678e92ac) helped identify the visible bloom pass for Jaxe’s lamp recorder and informed our motion tracking for bright lights. |
| Zalthor and zeex64 of ReVIctory | [Compiler passes and replacement shaders](https://github.com/JaxeMaster/Jaxe/pull/791) for hair, vertices, lighting probes and exposure. Zalthor also contributed [rendering without ray tracing](https://github.com/JaxeMaster/Jaxe/pull/795). |
| joeytho, sousanamain’s LARP, LARP More Better, Thanos, sov87 and wearefreess’s Sauce | [Full-resolution reflections](crates/jaxe-hle/src/reflections.rs) on car paint, glass and water. |
| soranerai, sanleesam, MarkPorohnja and the VODKA-RDNA team | [Glass sampling, reflection passes and tests](https://github.com/JaxeMaster/Jaxe/pull/355). |
| xmorvay’s [Morfin](https://github.com/xmorvay/Morfin), veloce and RedLightDOWN’s [VIvidia](https://github.com/RedLightDOWN/VIvidia) | [Reflection filtering](crates/jaxe-gpu/src/reflection.rs), its full-resolution guide, [buffer barriers](https://github.com/JaxeMaster/Jaxe/pull/359) and [phone lighting](crates/jaxe-gpu/src/phone.rs). |
| saka of [VIcity](https://github.com/saka-at/vicity), DexterZoo and Raikzer | VIcity’s [ray hit checks](https://github.com/JaxeMaster/Jaxe/pull/346), ambient lighting and PLACE optimization. DexterZoo wrote Split Joins and Raikzer inspired [selecting individual shaders](https://github.com/JaxeMaster/Jaxe/pull/396). |
| [larpxiaohu](https://github.com/larpxiaohu/xiaohu-launcher) and the VIctory contributors | [Xiaohu’s indirect light filtering](https://github.com/JaxeMaster/Jaxe/pull/515) for speckles under vehicles. |
| DAIIZIK | [Fixes for glass and block artifacts](https://github.com/JaxeMaster/Jaxe/releases/tag/v2026.12.10.1). |
| Pooldead and DexterZoo | Pooldead proposed the fix for [black tiles on decals](https://github.com/JaxeMaster/Jaxe/pull/527) and DexterZoo rewrote it for Jaxe. |
| sanleesam and whiledos | [Moving lights in fog and tile coordinates](https://github.com/JaxeMaster/Jaxe/pull/428) from VODKA. |
| Mateo, oVolkra, AndreaChiacchia, Altroo, Exxxy and bit-twins | [Cloud texture layouts and quality controls](https://github.com/JaxeMaster/Jaxe/pull/418) from LARP, VODKA, LARP-AMD and PengVIn. |
| zounio and the ZonX contributors, ka1qux, DILIH and GimzzyLarp | [Lens effects](docs/lighting/lens-effects.md), depth and fire fixes, and [culling detection](crates/jaxe-gpu/src/cullfirst.rs). |
| ByBogdy and the VIctoryBogdy team, larp-sousa, iws322112 and lucasreis1 | [Compute shaders](shaders/replace/fast-cs), including iws322112’s work via lucasreis1, plus [graphics defaults](https://github.com/JaxeMaster/Jaxe/releases/tag/v2026.12.16.1). |
| mr-zetra’s [Hyperport](https://github.com/mr-zetra/hyperport), MahanYTT’s [VIctory-MA](https://github.com/MahanYTT/VIctory-MA) and Legend | [Final gather shaders](shaders/replace/finalgather), [lighting history](shaders/replace/lighting-history) and [buffer offset corrections](https://github.com/JaxeMaster/Jaxe/pull/1055). |
| cool_fox, OceanDrive, nuntax and Trexies’ VIwork | [Uniform loads](crates/jaxe-shader/src/emit/bitcode/uniform.rs), [branch simplification and exposure fixes](crates/jaxe-shader/src/emit/bitcode/opt.rs), plus [puddle shader translation](crates/jaxe-shader/src/emit/lower.rs). |
| Darner’s OP-lite, hodenbaer, gamingwithhomie and clemthohere’s NEAT | [Sky reflections](https://github.com/JaxeMaster/Jaxe/releases/tag/v2026.12.16.1), [shadow tile classification](https://github.com/JaxeMaster/Jaxe/pull/346) and [sun shadow flags](https://github.com/JaxeMaster/Jaxe/pull/1049). |

## Hardware support

| Thanks to | What Jaxe learned or adapted |
| --- | --- |
| [alerthw](https://github.com/alerthw/SandyPascal), [cheato](https://git.chea.to/cheato/PascalVice), [Elzu400](https://github.com/Elzu400/vodka-ivybridge) and [2mhx and the PascalVODKA contributors](https://github.com/2mhx/pascalvodka-ivybridge-avx1-gtx10) | The [AVX1 loader comparison](docs/avx1-translation.md#how-this-compares-with-other-loaders) used their work to check function coverage, short instruction pairs, shared shift counts, byte blend masks, half conversions and rounding choices. |
| [g9031078886-tech and the Sandy Bridge testers](https://github.com/JaxeMaster/Jaxe/issues/861) | The AVX1 report and repeated i7-2700K runs guided the [loader experiments](docs/avx1-translation.md) from startup to driving. |
| ArcVI, trustno1-coder and ka1qux | [ArcVI](https://git.gtahub.st/ArcVI/larp-on-arc/src/commit/a0def001458a2ce8306e7656504203e4a31e9fba/crates/hustler-pc/src/render) informed generation-specific ray build ordering. [VIctory-NVIDIA](https://git.gtahub.st/github/trustno1-coder--VIctory-NVIDIA/src/commit/b97efa7676fd67da32f7a4e55cf846034b6c117c/crates/victory-gpu/src/mesh_rest.rs) and [Clancy](https://github.com/ka1qux/clancy-larp/blob/11a2ac6820dce430ab13f991fa780f16774047f1/crates/clancy-gpu/src/arc.rs) informed mesh state handling, allocator isolation and background work. |
| Intel DRM maintainers, Lebrontosaur, fuadaljami and the Battlemage Unified contributors | [Intel device IDs](https://github.com/torvalds/linux/blob/master/include/drm/intel/pciids.h), [AlchemistVI](https://github.com/Lebrontosaur/AlchemistVI/tree/e0f78ac5ad27efd49ac385c65eb314c71058e0f1) and [Battlemage Unified](https://github.com/fuadaljami/battlemage-unified/tree/b2561268bf4ad66ff45b29ef941abac2ddf6608d) informed when to use Jaxe’s existing triangle-weight fallback. |
| InternalEXE and the Coroq team, emil-011, MaxiMaster3557 and mvgu-pixel | [Coroq’s exposure ordering](https://git.gtahub.st/InternalEXE/coroq/src/commit/d2918b927cabe9932079c6209ace18921ae83206/engine/crates/coroq-gpu/src/host/arc/exposure.rs) and [Clancy Arc](https://github.com/mvgu-pixel/clancy-larp-intel-arc/tree/973aa86266ac792d9f823f17aa4a677ae8a76d6e) informed the waits before measuring exposure. |
| NotThatLonely, ivnls and Soematra | The [128 MiB case](https://github.com/NotThatLonelyy/Larpcity-igpu/tree/6c725dc68bff0e07db1dd4801f255a21beb75d25), [130V](https://github.com/NotThatLonely/vodka-arc130v/tree/134fe2068fa57e82678ca1e10c55b90947d6a008), [IntegratedArc](https://github.com/ivnls/IntegratedArc/tree/66a7f45315657afaaf0ebb443ac48644b4865d5f) and [Arc G3](https://git.gtahub.st/Soematra/vodka-arcg3/src/commit/567343593f15bb277848a139cb7c2c397f44436a) informed the separate shared-memory policy. |
| skuza-oss, skuzadev and the VODKA contributors | [Startup checks](https://github.com/JaxeMaster/Jaxe/pull/376), [NVIDIA shader preloading](https://github.com/JaxeMaster/Jaxe/pull/581), [pipeline scheduling](https://github.com/JaxeMaster/Jaxe/pull/609), heat haze controls and [menu behavior during frame warp](https://github.com/JaxeMaster/Jaxe/pull/1054). |
| iceboerg00, VGLALALA, LiquidChrist, LeagueRaINi and hodenbaer | [Radeon ray tracing, tinted glass and pedestrian shader fixes](https://github.com/JaxeMaster/Jaxe/pull/569) from VODKA, plus LARP-AMD’s [shader optimizer](https://github.com/JaxeMaster/Jaxe/releases/tag/v2026.12.15.1). |
| Triple-J of Sacirema | [RX 6000 shader fixes](https://github.com/JaxeMaster/Jaxe/pull/504) for discarded pixels, helper lanes and texture selection. |
| DominickDuh, panvarg, CuriousDominick, bokko1 and the VIctoryBogdy testers | [Isolating Radeon hangs](https://github.com/JaxeMaster/Jaxe/pull/698) during detail transitions and [identifying affected cable shaders](https://github.com/JaxeMaster/Jaxe/pull/808). |
| cgz12345, lucabae and [cicicitroen](https://github.com/cicicitroen/pascal-gtx10) | [VODKA Legacy](https://github.com/cgz12345/vodka-legacy) barrier translation and mesh emulation, Polaris pipeline research and pascal-gtx10’s [handling of ray misses](https://github.com/JaxeMaster/Jaxe/pull/672). |
| gabztoo, kazin1898, sazory28 and their contributors | [LumeGX-RDNA1](https://github.com/gabztoo/LumeGX-RDNA1) geometry shaders. Larp-Navi and LowSpec informed [capability checks and memory settings](https://github.com/JaxeMaster/Jaxe/pull/745). |
| larp-bandaid, larp-ghostx, GimzzyLarp and frizzynero’s Whiskey | [NVIDIA shadow, depth and tile fixes](https://github.com/JaxeMaster/Jaxe/pull/959), including work passed on through VODKA. |
| BoogieWoogie23 | [Cable rendering barriers](https://github.com/JaxeMaster/Jaxe/pull/351) from VODKA. |
| Aintor | [Diagnosing misaligned phone photos](https://github.com/JaxeMaster/Jaxe/pull/404) in VODKA-RDNA. |
| linkoovosh’s [LinkoArts-build](https://github.com/linkoovosh/LinkoArts-build) | [Deferred record rebuilding](apps/jaxe/src/heap_events.rs) from LarpCity. |
| VGLALALA’s VODKA-RDNA, Momenzi’s Vodka AMD and LarpCity | [Frame generation fallback](https://github.com/JaxeMaster/Jaxe/pull/352), [HUD-free frame copies](https://github.com/JaxeMaster/Jaxe/pull/363) and [lighting inputs for FSR](https://github.com/JaxeMaster/Jaxe/pull/514). |
| sakavc, Andbal23’s [RadeonVI](https://github.com/Andbal23/RadeonVI), VictoryX-dev’s [ReVIve](https://github.com/VictoryX-dev/Revive) and PengVIn | [FSR context checks](crates/jaxe-gpu/src/fsrfg.rs), [frame scheduling](crates/jaxe-gpu/src/dlssfg.rs), [recovery under memory pressure](https://github.com/JaxeMaster/Jaxe/pull/1052) and [camera projection for frame warp](https://github.com/JaxeMaster/Jaxe/pull/1053). |
| Triv89, gamingwithhomie and VGLALALA | [Checking for device loss before calling FSR](https://github.com/JaxeMaster/Jaxe/pull/855). |

## Streaming and scheduling

| Thanks to | What Jaxe learned or adapted |
| --- | --- |
| Sergey Aksenov and Ahmet Dedeler | [fast-bcpack](https://github.com/SergeAx/fast-bcpack) and its predecessor [bcpack-rs](https://github.com/Ahmet-Dedeler/bcpack-rs) for texture decoding. |
| Microsoft, Xbox2Windows contributors, HolyRoses and Sergii Kudlai | The [decoder notices](release/fast-bcpack-notices.md) trace work from silicon-rans, Xbox2Windows, gta6x and bcdec. |
| Texbirds’ Foxhound and [DropItLikeItsHot](https://github.com/RicerBoy/DropItLikeItsHot) | [Batching work across AVX2 lanes](crates/jaxe-formats/src/bcpack/avx2.rs) in the BCPack decoder. |
| Zalthor, zeex64 and SovietBearz0r | ReVIctory’s [upload and queue scheduling](https://github.com/JaxeMaster/Jaxe/pull/577), [geometry reuse](https://github.com/JaxeMaster/Jaxe/pull/575), [shader reuse and timing tools](https://github.com/JaxeMaster/Jaxe/pull/468) and [texture feedback experiments](https://github.com/JaxeMaster/Jaxe/pull/825). |
| Gatewayzero and LarpCity, iceboerg00, zounio, iPixzl and sousanamain | [Moving GPU submissions to a worker](crates/jaxe-gpu/src/submitahead.rs), [texture residency](crates/jaxe-gpu/src/paging.rs), [shared uploads and frame pacing](https://github.com/JaxeMaster/Jaxe/releases/tag/v2026.12.15.3). |
| ByBogdy, Nipeno, RicerBoy and ka1qux | VIctoryBogdy’s [memory pools and barrier handling](crates/jaxe-gpu/src/barriers.rs). [Direct buffer uploads](crates/jaxe-gpu/src/shadow/objdirect.rs) trace back to DropItLikeItsHot and clancy-bogdy. |
| adwen-007, Antoniazog493, koolaid and Nerr | [Reusable copy buffers](https://github.com/JaxeMaster/Jaxe/blob/bb62401b13ed8fe2186c895dd13ed9359d85afef/crates/jaxe-gpu/src/heaps/copies.rs#L1-L2), clearing rules and small buffer placement through larp-nerr. |
| AGVibecoder’s [Kestrel](https://github.com/AGVibecoder/Kestrel), niansi12580’s [Kestrel-Next](https://github.com/niansi12580/kestrel-next), TreXito and LarpCity | Avoiding redundant [barriers](crates/jaxe-gpu/src/barriers.rs) and [buffer notifications](https://github.com/JaxeMaster/Jaxe/pull/502) through VODKA. |
| sanleesam, v8816, ExzoTikStyle and wingvindev | [Draw record recovery](https://github.com/JaxeMaster/Jaxe/pull/345), [protecting pending storage writes](https://github.com/JaxeMaster/Jaxe/pull/857) and [handling texture allocation failures](https://github.com/JaxeMaster/Jaxe/pull/1036). |
| gamingwithhomie, mihalij and faisalkindi | Fixes from LARP and Tequila for [retrying damaged reads](https://github.com/JaxeMaster/Jaxe/pull/1040), [waiting for streaming](https://github.com/JaxeMaster/Jaxe/pull/851), [pack entries](https://github.com/JaxeMaster/Jaxe/pull/852), [texture records](https://github.com/JaxeMaster/Jaxe/pull/853) and [job events](https://github.com/JaxeMaster/Jaxe/pull/856). |
| Elijah-J, VGLALALA and rodziggy | [Storage recovery](https://github.com/JaxeMaster/Jaxe/pull/1044) and [queued work during shutdown](https://github.com/JaxeMaster/Jaxe/pull/1046) from VODKA. |
| hasmangreg, ivorycrayon, the LARP, VODKA and VODKA-RDNA teams | The [shared byte limit](https://git.gtahub.st/VGLALALA/vodka-rdna/src/commit/5564fcdbd3b48e52b9ccdd1167502db2a4d4c854/crates/larp-gpu/src/poolheap.rs#L792-L807) from [LARP #1816](https://github.com/larpcity/larp/pull/1816) via [VODKA #215](https://git.gtahub.st/github/skuza-oss--vodka/issues/215) informed [Jaxe’s alias heap placement](crates/jaxe-gpu/src/poolheap.rs). |
| SlickAmogus, MiniXS and funkyraptorzz’s [funk-larp](https://github.com/funkyraptorzz/funk-larp) | [Tighter allocation alignment](https://github.com/JaxeMaster/Jaxe/blob/bb62401b13ed8fe2186c895dd13ed9359d85afef/docs/vodka-077.md#L44) in VODKA and [heap layout choices](crates/jaxe-gpu/src/poolheap.rs). |
| The VODKA and ReVIve contributors | [Tracking write locks](https://github.com/JaxeMaster/Jaxe/pull/1050) and [mapping geometry](https://github.com/JaxeMaster/Jaxe/pull/610) to GPU memory. |
| djesseazy’s [VIctory-INTEL](https://github.com/djesseazy/VIctory-INTEL), JustNowaa’s [JustCity](https://github.com/JustNowaa/JustCity), ka1qux’s [clancy-larp](https://github.com/ka1qux/clancy-larp) and VODKA | [Worker priorities and the order of rendering tasks](docs/cpu.md). |

## Research

These investigations, experiments and design ideas helped us write and test Jaxe’s own implementations.

| Thanks to | What we learned |
| --- | --- |
| joshdude’s PengVIn, TrustNo1’s Darner Native, Joey and Doc of Sauce | [Simulation scheduling](https://github.com/JaxeMaster/Jaxe/pull/913), [fog resolution and depth filtering](https://github.com/JaxeMaster/Jaxe/pull/950). |
| Baphomet and the Hustler team | [GPU memory residency and command recording](https://github.com/JaxeMaster/Jaxe/pull/757), including Hustler’s [renderer inventory](https://github.com/JaxeMaster/Jaxe/pull/926). |
| Nik1313132, Noologos, MiB119 and rison1337 | [Upload accounting, Intel instruction handling, frame pacing and road textures](https://github.com/JaxeMaster/Jaxe/pull/465) in VODKA. |
| Prosecco, Beer, [LARP More Better](https://github.com/larp-more-better/larp-more-better), skuza and the VODKA teams | [Separate road sampling and shadow correction](https://github.com/JaxeMaster/Jaxe/pull/997), [mouse timing](https://github.com/JaxeMaster/Jaxe/pull/1018), [worker contention](https://github.com/JaxeMaster/Jaxe/pull/829) and [startup profile selection](https://github.com/JaxeMaster/Jaxe/pull/360). |
| YusufDemirtasGit, kGierek and CUWF | [Season changes and rain behavior](https://github.com/JaxeMaster/Jaxe/pull/568). |
| sanleesam and KrakeKrip | [Lighting under moving cars](https://github.com/JaxeMaster/Jaxe/pull/433). |
| ranunculoideae’s Delphinium and atrawgn’s FEFP | [Shader precision and bloom](docs/lighting/lens-effects.md). |
| FEFP, RicerBoy’s DropItLikeItsHot and DanShag’s deVIant | [Glare and lens flares](https://github.com/JaxeMaster/Jaxe/pull/1003). |
| bonemeld’s El1xr, HumanlyDev’s HUMAN and BarleyPitta | [Water reflections without ray tracing](https://github.com/JaxeMaster/Jaxe/pull/954) and an early [shadow workaround](https://github.com/JaxeMaster/Jaxe/releases/tag/v2026.12.09.3). |
| InternalEXE’s Coroq, MorizBrasco’s AMER and the VODKA Legacy team | [Feature checks and low-memory profiles for older cards](https://github.com/JaxeMaster/Jaxe/pull/867). |
| VODKA-RDNA, LARP-AMD, victory-memory-stack, Sauce, INFIERNO’s Vilocity and PlayGreg6 | [Responding to paging stalls](https://github.com/JaxeMaster/Jaxe/pull/430), [texture aging](crates/jaxe-gpu/src/mips.rs) and [reusing read buffers](https://github.com/JaxeMaster/Jaxe/pull/883). |
| ClemEsBot1’s Vodka Continued, Tequila, Sauce, Sacirema, LarpCity, LARP More Better and Prosecco | [Radeon memory experiments](https://github.com/JaxeMaster/Jaxe/pull/875) and [recovery from streaming and device failures](https://github.com/JaxeMaster/Jaxe/pull/1001). |
| proneon’s Vertex and [Tequila Sunrise](https://github.com/nglsummercool/tequila-sunrise) | [Checking script edits](https://github.com/JaxeMaster/Jaxe/pull/1070) before applying them. |
| ReVIctory | Camera and streaming data for the [detached benchmark camera](https://github.com/JaxeMaster/Jaxe/pull/490). |
| VODKA, VIcity, MrEikka and LARP More Better | [Bug report forms](https://github.com/JaxeMaster/Jaxe/pull/344), [crash log selection](https://github.com/JaxeMaster/Jaxe/pull/371) and [grouping repeated Windows errors](https://github.com/JaxeMaster/Jaxe/pull/394). |
| AGVibecoder’s KXR, LARP-AMD, wizard369op’s WizardSlop and ReVIve | References for [Radeon cable rendering](docs/amd/AMD_CRASH_FIXES.md) and [RX 6000 shader checks](https://github.com/JaxeMaster/Jaxe/pull/504). |

## Mods and tools

Some of these projects run separately or install on request. Their authors maintain their own releases.

| Thanks to | Project or contribution |
| --- | --- |
| letilav0 and ACDevkit | [VISE](https://github.com/letilav0/VISE) and [Kerosene](https://github.com/ACDevkit/Kerosene), including the versions Jaxe patches for compatibility. |
| traidy2222 and the FasterMP contributors | [sixm, now FasterMP](https://github.com/JaxeMaster/Jaxe/releases/tag/v2026.12.18.3), and its multiplayer server browser. |
| modpapi, [0x000NULL](https://github.com/0x000NULL/vicehook) and the Menyoo team | ScriptHook VI’s NativeDB via ViceHook for [co-op](crates/jaxe-coop/data/addresses.tsv), ViceHook’s [native calls](crates/jaxe-coop/src/game.rs) and Menyoo’s [benchmark plugin interface](tools/jaxe-bench-plugin/src/lib.rs). |
| StuartVoid, Zyder and worldsmithh | [Prone Firing](https://github.com/JaxeMaster/Jaxe/pull/862), building on [Zyder’s prone controls](https://github.com/65tiankehan/worldsmith-prone-firing) and WorldSmith. |
| kunaiss and mastersword64 | [Custom Radio](https://github.com/kunaiss/GTA-6-Custom-Radio-Station) and [GTA6-FM](https://github.com/mastersword64/GTA6-FM) documented the radio wheel, labels and texture layout used for Self Radio. |
| The Symphonia team | [Symphonia](https://github.com/pdeljanov/Symphonia) decodes local audio and reads track metadata (MPL 2.0). |
| gcardoso93 and kunaiss | [Wheel song and artist lookups](https://github.com/kunaiss/GTA-6-Custom-Radio-Station/blob/8bc87c065b8b2353b52517d332cf626a6b3f5fb2/src/song_hook.cpp), [vehicle exit timing and parked audio](https://github.com/kunaiss/GTA-6-Custom-Radio-Station/blob/8bc87c065b8b2353b52517d332cf626a6b3f5fb2/src/plugin.cpp) and [wheel text placement](https://github.com/kunaiss/GTA-6-Custom-Radio-Station/blob/8bc87c065b8b2353b52517d332cf626a6b3f5fb2/docs/screenshot.png) informed Self Radio. |
| c4k3ss and hech765 | [Song label caching](https://github.com/c4k3ss/GTA-VI-Spotify-Radio/blob/46b343dbabd5c367ba2cf3ac412c37ed89b43e07/asi/src/songs.rs) and [radio integration research](https://github.com/hech765/GTA6-Local-Radio-Mod/blob/5123c7e4defc05f8938a1245c2a9bfa9f9b9999d/src/engine_hooks.cpp) helped check the wheel behavior. |
| Geovannisz | [Spotify Radio Bridge](https://github.com/Geovannisz/Spotify-Radio-Bridge) and [Leonida Exchange](https://github.com/Geovannisz/leonida-exchange). |
| skicarver522 | [VI Emotes](https://github.com/skicarver522/VI-Emotes). |
| ZazaTsar | [The Contractor](https://github.com/ZazaTsar/the-contractor). |
| Sweet-Victory | [Protagonist Swap](https://github.com/Sweet-Victory/protagonist-swap-mod). |
| Leering and contributors | [PandaMart](https://github.com/Leering/PandaMart). |
| trevaun23 | [ViceNet](https://github.com/trevaun23/ViceNET). |
| sylvester | [Vice Hustling](https://github.com/Sylvester404/VICEHUSTLING). |
| vicegarage | [ViceGarage suite](https://github.com/vicegarage/vicegarage). |
| 3z (3zwr1) | [AMD-NR](https://github.com/3zwr1/AMD-NR---OptiScaler) and its frame warp ideas. |
| TheAutomatic | [OtterRR](https://github.com/TheAutomatic/OtterRR). |
| mochizuki0323 and VGLALALA | [Mochi](crates/jaxe-gpu/src/nr.rs) uses DLSSNR-AMD through VODKA-RDNA. |
| [Apex Compute](https://github.com/apex-compute/ANR), aa-stdioh and the orr team | The ANR SDK and [integration references](https://github.com/JaxeMaster/Jaxe/pull/1080) from [Tequila](https://github.com/Ememas07/tequila/pull/109) and [orr](https://github.com/pavlov-net/orr/pull/569). |
| versodv | [NoExcuse-SR](https://github.com/versodv/NoExcuse-SR) and [NoExcuse-FG](https://github.com/versodv/NoExcuse-FG). |
| Vancete | [DittoSR](https://github.com/Vancete/DittoSR). |
| Cyboman and rolandinus | [FSR shader overrides and verification data](https://github.com/JaxeMaster/Jaxe/pull/941). |
| [VIrage](https://github.com/VIrage-bench/VIrage), [PresentMon](https://github.com/GameTechDev/PresentMon), Tracy and DoepDopiDope | Benchmark routes, frame measurement, [profiling](crates/jaxe-tracy) and a [public recording used to test CPU temperature readings](https://github.com/JaxeMaster/Jaxe/pull/347). |

## Libraries

| Thanks to | What Jaxe uses |
| --- | --- |
| AMD, Microsoft, Intel and NVIDIA | [D3D12 Memory Allocator](crates/jaxe-gpu/d3d12ma/NOTICES.txt), [DirectX, FidelityFX and XeSS](release/optiscaler/Licenses), [GDK bindings](https://github.com/JaxeMaster/Jaxe/pull/1026), DLSS and [NVIDIA Image Scaling](crates/jaxe-gpu/src/nis). |
| Valve, AMD and the Mesa contributors | Mesa’s [GFX10 opcode names](crates/jaxe-shader/src/gfx10/opcodes.rs) and [texture addressing](crates/jaxe-formats/src/texture.rs). |
| [OptiScaler](https://github.com/optiscaler/OptiScaler), Tatsuyuki Ishi and the LatencyFleX 2 contributors | [Upscaler integration and latency control](release/optiscaler/version.txt). |
| [dashdogy](https://github.com/dashdogy/MFG-Unlocker) and Michael Robles | [MFG Unlocker](release/optiscaler/plugins/LICENSE-MFGUnlocker.txt). |
| MrEikka, Zalthor, Mesa RADV, [vkd3d-proton](https://github.com/HansKristian-Work/vkd3d-proton), DXVK, DirectX-Headers and zlib contributors | [RADV on Windows](https://github.com/JaxeMaster/Jaxe/pull/1006). The [authors and notices](https://github.com/JaxeMaster/Jaxe/tree/bb62401b13ed8fe2186c895dd13ed9359d85afef/release/radv/licenses) credit the teams, including Philip Rebohle, Joshua Ashton, Robin Kertels and Jeffrey Ellison for DXVK, and Jean-loup Gailly and Mark Adler for zlib. |
| FFmpeg, SDL, Linux HID and Steam Input contributors | [XMA audio decoding](crates/jaxe-formats/src/xma.rs), [decoder tables](crates/jaxe-formats/src/xma/tables.rs) and [controller support](crates/jaxe-hle/src/modules/gameinput.rs). |
| Cooper, Harvey and Kennedy, Howard Hinnant, Sattolo, Frisvad and Duff | [Compiler analysis](crates/jaxe-shader/src/emit/bitcode/opt.rs), [calendar conversion](crates/jaxe-coop-shell/src/live.rs), [shuffling](crates/jaxe-gpu/src/overlay/perf.rs) and [tangent frames for lighting](shaders/replace/fast-cs/2dc364df5d3278b8.compute.hlsl). |
| Rust and the maintainers of our [direct dependencies](Cargo.toml) and [their dependencies](Cargo.lock) | The compiler and libraries behind Jaxe, including Windows bindings, instruction decoding, memory allocation, compression, audio and diagnostics. |

## Keeping the list current

When you use someone else’s work, add or update a row in the same change. Give the original author or team, link the project or specific change and say what you used. If a fork brought the work to you, credit both. Keep the [license and source notices](README.md#credits-and-licensing) with the work.

The original authors of several older ports are still unknown. These include [keyboard and mouse input](crates/jaxe-hle/src/modules/gameinput/mnk.rs), [controller haptics](crates/jaxe-hle/src/modules/gameinput/haptics.rs) and [ray tracing settings](crates/jaxe-gpu/src/rtfast.rs). If you know the original author or spot a missing credit, please [send a correction](https://github.com/JaxeMaster/Jaxe/issues) with a source link.

Special thanks to MrEikka, JaxeMaster, SovietBearz0r, DexterZoo, Zalthor, sak0a, Nahkaisukki, xarty-develop, LoongMo, n-xsi, Geovannisz and eren-kemer for their work on Jaxe itself.

Thank you to all [Jaxe contributors](https://github.com/JaxeMaster/Jaxe/graphs/contributors), translators, testers and players who shared reports and helped verify fixes.
