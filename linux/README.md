# Jaxe for Linux

Jaxe as a Linux program. It draws with Vulkan and needs no Wine or Proton. It has the launcher, the F1 panel, the F10
menu and the benchmark of the Windows build, whose source is in the repository root.

## What you need

- A 64-bit PC with an AVX2 processor and glibc 2.36 or newer, such as Arch, Fedora 37, Debian 12, Ubuntu 24.04 or
  anything later. Wayland and X11 both work.
- An AMD RDNA 2, RDNA 3 or RDNA 4 card. So far this build has only been tested on an RX 9070 XT. NVIDIA cards use the
  driver you have installed and are untested. It also runs with 8 GB of video memory, but slower. That was tested at
  1080p by limiting a 16 GB card.
- Your own copy of the game, version 1.0.2.1. Jaxe contains no game files.
- For AMD, the packages the first setup builds its driver with. The launcher names the ones that are missing. On Arch:
  `git python gcc pkgconf ninja glslang make flex bison libxcb libx11 libxshmfence libxrandr wayland`

## Start

Unpack the release and run `./jaxe`. Pick the game folder. On AMD, click **Set up** and install the AMD driver. Then
press **Play**.

That setup downloads the source of Mesa 26.3.1, adds Jaxe's patches and builds a Vulkan driver from it into
`~/.local/share/Jaxe/deps`. Only Jaxe uses that driver. The one your system uses is not touched. FSR 4 and
other optional parts are downloaded when you switch them on.

The first start compiles shaders and takes longer than later ones.

| Key | What it does |
|---|---|
| F1 | Performance panel: full, compact, strip, frame rate only, hidden |
| F10 | Jaxe menu: picture, controls, HUD, pad and mods, changed while you play. On a pad: LB + RB + View |

Both have a frosted glass background in SDR. They stay solid in HDR, with frame warp and while frames are generated.
Start jaxe with `JAXE_OVERLAY_GLASS=0` to keep them solid always, or with `JAXE_OVERLAY_GLASS=fg` to try the glass with
frame generation too (not with AMD's FSR). `JAXE_F10_STYLE=list` keeps the glass F10 menu a list of text.

All keys are listed in [`KEYBINDS.txt`](KEYBINDS.txt). DualSense trigger effects and some 8BitDo pads need a rule from
`udev/`; how to install it is written in the file.

Settings are in `~/.config/Jaxe/config.toml`. Saves, mods, drivers and benchmark results are in `~/.local/share/Jaxe`,
logs in `~/.local/state/Jaxe/runs`. The launcher says when a new Linux version is out and installs it with one click. It
never takes a Windows release.

## Benchmark

**Play → Run Benchmark** flies the lap of the Windows build: the same route, start save, time of day and settings, and
the same score (average, 1% and 5% lows, the share of seconds at 58 fps or more, the worst p99 frame). Keep the window
in front while it runs. Run it twice after an update and compare the second run, since the first one compiles shaders.
Compare it with Windows release 2026.12.22.1 or newer; older ones fly the same route in another way.
[The benchmark document](https://github.com/JaxeMaster/Jaxe/blob/linux/linux/contract/benchmark.md) describes the lap and the score.

## Findings

[`FINDINGS.md`](https://github.com/JaxeMaster/Jaxe/blob/linux/linux/FINDINGS.md) lists what made this build faster, what
did not help and how it was measured.

## Build it yourself

Rustup installs the toolchain named in `rust-toolchain.toml`. On Arch the libraries are
`base-devel git python glslang ninja cmake vulkan-headers vulkan-icd-loader libxcb libx11 libxshmfence libxrandr wayland libpipewire libxcursor libxi libxss libxkbcommon-x11 fontconfig alsa-lib libpulse`.

```sh
cd linux
cargo build --release --locked -p jaxe
./target/release/jaxe
```

`.cargo/config.toml` builds for the processor of the PC you build on, so that binary may not start on another one.
Release builds are made for any AVX2 processor (`x86-64-v3`).

The benchmark's start save comes with the release (`bench/save`), not in the source. Put that folder in
`~/.local/share/Jaxe/bench/save` to fly the lap with your own build.

[The mod guide](https://github.com/JaxeMaster/Jaxe/blob/linux/linux/mods/mods.md) explains how to write a mod.

## License

GPL-3.0, see [`LICENSE`](LICENSE). The authors are listed in [`AUTHORS.md`](AUTHORS.md), third-party notices in
[`THIRD-PARTY.md`](THIRD-PARTY.md).
