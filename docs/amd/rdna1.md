# RX 5000 compatibility

The current launcher selects **RX 5000** automatically for Radeon RX 5300, 5500, 5600 and 5700 models, including mobile and XT variants. The device probe also checks AMD Navi 10, 12 and 14 PCI IDs. The launcher shows a dedicated RX 5000 card, and F1 shows the profile during play. Selecting this card saves Auto so changing GPUs updates the profile. Explicit display and streaming choices take precedence over automatic settings.

## Starting settings

Auto uses Series S and FSR Performance. The display limit also takes the monitor into account. These are experimental defaults, with physical RX 5000 testing still pending.

| Dedicated memory | Profile output limit | Requested streaming budget | Initial mesh output | Indexed unpack |
| --- | --- | --- | --- | --- |
| 4 GB | 720p | 1,200 MiB | 64 MiB | Off |
| 6 GB | 936p | 1,800 MiB | 128 MiB | Eligible pipelines |
| 8 GB | 1080p | 2,400 MiB | 256 MiB | Eligible pipelines |

The engine checks the active AMD adapter, shader model 6.6 and confirmed absence of mesh shaders. It uses enhanced barriers when available and permits legacy barriers on explicit feature absence. Shader preparation and play share device selection. The engine keeps native barycentrics when available and otherwise passes triangle weights and explicit vertex values to the pixel shader. Shader translations and driver pipeline blobs have separate compatibility keys.

When hardware rays are unavailable, the engine uses ray misses and compatible lighting replacements. With **Speckle filter** set to **Profile**, the launcher selects spatial repair for missing diffuse samples on RX 5000. Choose **Off** to disable automatic repair or **On** for both filters. Advanced overrides still apply. The RX 5000 profile also requests an outlier filter for reflections. These filters use available surface data. Missing off-screen illumination, haze, shadow quality and changes in motion need visual review.

Mesh output can shrink under allocation pressure. On eligible cards an additional index buffer takes a quarter of the output size. The engine uses serial unpack for per-primitive or per-corner values and when indexing would add passes. A single indirect dispatch can span the full 65,535 groups even with a 32 MiB output. The CPU records possible continuation slots and the GPU skips empty commands. Counted and multi-record lists share a bounded group map. The engine retries temporary scratch allocation failures after a one-second cooldown.

Two adjacent, uncounted, single-record mesh calls can share preparation when both shader stages pass the safety checks. Each call retains its own group numbering and draw order. The second call reuses the first output after the draw finishes. An intervening command or list boundary prevents pairing.

On Windows with Wave64 the engine also tries the paired color and mask replacements for known weapon sights. The AMD exclusion of their native mesh pipelines remains in force.

## Troubleshooting

In Advanced variables set one of these values and restart. Remove the entry to restore the default. Changing the shader path can require shader preparation again.

| Setting | Effect |
| --- | --- |
| `JAXE_RDNA1_AUTO=0` | Disable automatic RX 5000 tuning and renderer compatibility. Devices without enhanced barriers may fail startup and mesh geometry may be missing. |
| `JAXE_RDNA1_PIXEL_GUARD=0` | Keep individual texture and sampler indices when checking unexpected materials. |
| `JAXE_RDNA1_BARY=0` | Use approximate interpolation on devices without native barycentrics. |
| `JAXE_RDNA1_FAST_MESH=0` | Use serial unpack and disable pairing. |
| `JAXE_RDNA1_PAIRS=0` | Disable adjacent draw pairing independently. Use `observe` to count candidates while keeping separate draws. |
| `JAXE_ASTRA_RETICLE_RELAY=0` | Disable the weapon sight replacements without changing the AMD crash guard. |
| `JAXE_MOTION_DENOISE=0` | Disable the spatial lighting repair. |
| `JAXE_RDNA_REFLECTIONS=0` | Disable the reflection filter. |

## Development notes

The geometry stage adapts [LumeGX-RDNA1 v1.0.14](https://github.com/gabztoo/LumeGX-RDNA1/blob/a3f2bbca585c2dc821b72c6635ae4e371c4c1149/crates/larp-shader/src/emit/bary.rs) under GPL-3.0-or-later. [Vodka Legacy](https://github.com/cgz12345/vodka-legacy/tree/999b5fc01317b5707a6a39b80f1923bd3f9de746), [Larp-Navi](https://github.com/kazin1898/Larp-Navi/tree/d92fd78b74adb0dce9aa3256b7e5177987c16c1a) and [LowSpec](https://github.com/sazory28/vodka-nomesh-lowspec/tree/88737c953b3f2ccf706ce1c56c895ea98718439f) informed the pixel guard, capability checks and memory tiers. Jaxe uses its own indexed conversion and retains the existing no-ray lighting passes.

For device validation, run the launcher tests with `tools/test_auto_profile.ps1` and `-Wpf -Rdna1` in STA mode. Run the isolated D3D12 tests in separate processes. The triangle test needs DXC on PATH. The pipeline fixtures also need a compatible shader sample cache and built replacement shaders. Verify a cold start, a warm restart, indoor and outdoor transitions, traffic, moving characters and glass on actual hardware before drawing conclusions about playability or performance.
