# Native FSR 4 Exact

**Profile and FSR use stock FSR on every GPU**, even with matching packs installed. Choose a provider under **Graphics > Upscaling > Upscaler** and restart for offline play.

| GPU | Upscaler option | Required files |
| --- | --- | --- |
| RX 6000 and RX 7000 | FSR 4 INT8 Exact (RX 6000/7000) | The matching full Exact pack |
| RX 6000 and RX 7000 | NoExcuse-SR | The separately installed OptiScaler plugin and shader cache |
| RX 9000 | FSR 4 FP8 Exact (RX 9000) | A verified FP8 pack |

Older profiles with **Native FSR 4 Exact > Auto** or **Off** stay on stock. An explicit **On** with Profile or FSR and the FSR version set to Auto or 4.1 migrates to the INT8 choice once. Saved FSR 3.1 and other upscaler choices are preserved. No provider is downloaded by selecting it.

## INT8 Exact on RX 6000 and RX 7000

Use only a separately reviewed runtime. A matching SHA-256 verifies file identity but cannot establish safety or compatibility. The launcher recognizes the full Exact variant from [Cyboman’s November 22 release](https://github.com/zgauthier2000/fsr4-shader-performance-overrides/releases/tag/dll-2026-11-22). Lite and Lossy are excluded.

The directory is `bin\fsr-exact\rx6000` or `bin\fsr-exact\rx7000` according to the GPU. It must contain exactly three regular files.

| File | Expected contents |
| --- | --- |
| amd_fidelityfx_loader_dx12.dll | Identical to the current copy in bin\fsr |
| amd_fidelityfx_framegeneration_dx12.dll | Identical to the current copy in bin\fsr |
| amd_fidelityfx_upscaler_dx12.dll | The matching GPU archive's exact/ file |

Keep bin\fsr intact. Recheck both companions after updates. Missing or mismatched files select stock before launch. The launcher cannot recover automatically from a DLL failure after startup.

## Selection and verification

Select **FSR 4 INT8 Exact (RX 6000/7000)** and restart. Both Exact choices request native FSR 4.1 and preserve the saved version for when you switch back. AMD-NR, OptiScaler, Native Mochi, multiplayer, recovery, forced FSR 3 and manual runtime paths bypass the Exact pack. Restart after changing provider, including after changing version through F10.

Check the launch summary for the requested family, then confirm the FidelityFX loader directory and selected provider in the engine log. A request alone does not establish that the driver used Exact. To revert, select **FSR** and restart.

## Trying FSR 4.1.2 Lite

Choose **Graphics > Upscaling > Upscaler > FSR 4.1.2 Lite (Experimental)** and restart. Lite asks the bundled OptiScaler for the smaller INT8 model. Selecting FSR restores the saved FSR version with stock files. Quality and sharpening remain independent.

Use Home to check the model in OptiScaler. Look for Lite or FSR4L-i8. Seeing FSR 4.1 alone does not confirm Lite. The bundled configuration lists Lite for the Vulkan driver runtime. Availability through DirectX 12, image quality and performance are unverified.

Other proxy modes and Native Mochi take priority. Missing launcher components leave regular FSR selected. A manual OptiScaler installation keeps its own settings. To revert, select FSR and restart.

## NoExcuse-SR on RX 6000 and RX 7000

1. Select **Graphics > Upscaling > Upscaler > NoExcuse-SR**. Use **Get NoExcuse-SR** to open the [official installer page](https://github.com/versodv/NoExcuse-Launcher/releases/latest). The button prepares an empty OptiScaler custom folder if needed. Jaxe does not download the installer or supply the plugin.
2. In the official installer, point to Jaxe’s `bin` folder, choose the OptiScaler plugin and finish generating the shader cache. Leave the original AMD files in `bin\fsr` alone. Jaxe recognizes the [v2.2.6 provider](https://github.com/versodv/NoExcuse-SR/releases/tag/v2.2.6) at `bin\OptiScaler\custom\NoExcuse-SR\ffx\amd_fidelityfx_upscaler_dx12.dll`. The [author’s terms](https://github.com/versodv/NoExcuse-SR/blob/main/LICENSE) apply to the separate installation.
3. Choose a **NoExcuse-SR mode** and restart for offline play. **Quality** requests FSR4+, **Balanced** requests FSR4- and **Performance** requests FSR4- Lite. The separate **Upscale quality** setting controls render resolution.
4. Check for **NOEXCUSE-SR LOADED** in the performance overlay. Use **Home > Plugins > NoExcuse-SR** to check the actual mode. Jaxe checks the provider file, original AMD core and shader cache index at launch. A missing or mismatched installation leaves regular FSR selected. A manually configured OptiScaler installation retains control.

## FP8 Exact on RX 9000

Choose **Graphics > Upscaling > Upscaler > FSR 4 FP8 Exact (RX 9000)** and restart for offline play. This uses the native AMD loader. Without a verified runtime you get regular FSR 4.

The launcher recognizes the reviewed `4.1.2R4` build by its complete SHA-256 (`036aaf8898da9d08bcfe985f391e64cf8f6dd2ece9e69525c161d5fdf7e05681`). It still checks stock and companion files. A separate local approval takes precedence if present. Jaxe does not include an RX 9000 pack. [Upstream PR #57](https://github.com/zgauthier2000/fsr4-shader-performance-overrides/pull/57) publishes shader checksums. Those checksums alone cannot identify or approve a complete DLL.

### Verifying a separate FP8 build

For maintainers with an independently reviewed build of the default 4.1.2 variant, keep the original AMD 4.1.2.4555 files in `bin\fsr`. Put only the reviewed upscaler and matching stock loader and frame generation DLLs in `bin\fsr-exact\rx9000`. Use the same three filenames as in the table above. Save the [pinned checksum list](https://github.com/zgauthier2000/fsr4-shader-performance-overrides/blob/470b6c3c8f37a2bf031ec646f7429713a83d3e38/windows/rdna4/check/4.1.2.sha256) as a raw file.

```text
python -B tools/confirm_fp8_exact.py <Jaxe-folder> <4.1.2.sha256> --approved-sha256 <reviewed-DLL-hash>
```

Use the SHA-256 from the independent review. A hash supplied by an unknown pack cannot establish trust. The tool reads the files without loading them, checks the complete DLL and all 156 expected shaders, then saves the approved digest in `fp8-exact.sha256` next to the launcher. It refuses to overwrite an existing approval. Recheck the runtime before replacing that file after an update.

The launcher checks the files again on Play. Look for **FSR 4 FP8 EXACT LOADED** in the performance overlay. This confirms the expected module is loaded with FSR 4 selected. It cannot certify which shaders ran or whether performance improved.

## Switching back

Choose **FSR** or **Profile** and restart. Disable independently configured proxy modes and custom runtime paths if you want to use the stock AMD files. These launcher checks run before startup. A crash inside a running third-party DLL still requires a restart.
