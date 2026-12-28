# Kerosene for jaxe on Linux

Kerosene as a native mod for [jaxe](https://github.com/JaxeMaster/Jaxe) on Linux. jaxe there loads only native mods
(`.so`), so `Kerosene.asi` and `ViceHook.dll` can't run in it. This is what takes their place: ViceHook's SDK
functions and the few Win32 calls Kerosene uses, over jaxe's mod interface (1.6 or newer).

Offline story mode only, for the same game build as Kerosene itself (Xbox Series 1.0.2.1).

## Install

1. Close the game. Unpack the `kerosene` folder into `~/.local/share/Jaxe/mods/`, so that
   `~/.local/share/Jaxe/mods/kerosene/mod.toml` exists.
2. In jaxe's launcher, open Mods and switch Kerosene on. Mods start switched off.
3. Start the game. **F4** opens the menu, or RB + Left on a pad.

Delete an older `Kerosene.asi` / `ViceHook.dll` from that folder if you put one there: jaxe never loads them. Settings and
your saved things are in `mods/kerosene/Kerosene/`; keep that folder's `.ini` files when you update.

## Keys

F4 menu, F2 clean recording, F6 Ghost, F7 Spooner, F11 Noclip, `=` favorite. F1, F3, F8, F9, F10, F12 and Home are
jaxe's own and aren't offered. Every key can be changed in Kerosene's Keybinds page.

## What some features need

- Sounds: `libsndfile`. Pasting: `wl-clipboard` on Wayland, `xclip` or `xsel` on X11. Theme fonts by name: `fontconfig`. Workshop and update checks: `curl`.
- The update check asks `git.kerosene.gg`, and GitHub if that gives no answer: a few seconds after each start, and when you
  press Latest Release in Settings > Advanced. It is on from the start; Check for Updates on the same page switches it off.
  Updates aren't installed from the menu: unpack a new build over the old folder.
- The Workshop is off, and asks for nothing, until you switch it on in Settings > Advanced > Workshop. From then on it asks
  `kerosene.gg` when you use it and at each start (Check at Start), and updates the themes you got there (Auto-Update Themes).
- Whoever is asked sees your IP address and Kerosene's version.

## VISE

VISE (jaxe's own switch on the Mods page) and Kerosene can both be on. VISE 0.9.5 hooks the same routine as jaxe, which
then drops every mod; as the game starts, Kerosene moves VISE's hook out of the way and runs it itself each frame. jaxe's
log says "VISE runs too". The game can take a few seconds longer to start. If no mod loads, switch VISE off.

## Saves

While you play as another model, Kerosene holds the game's autosaves and queued saves back and makes them once you're
yourself again. jaxe doesn't let a mod stop a save you make in the game's own menu: a line at the top of that menu says to
change back first, and a notice tells you when one was made all the same.

## Not in this build

- Windows addons (`.asi`/`.dll`): they are Windows programs, and there is no Windows code in this game process.
- KERO Radio, Take Screenshot and what only addons use (map markers, game pop-ups and the like): they need parts of
  ViceHook that have no match here yet. Their rows are grey and say so.
- The game's own Pricedown for titles. With the letter pictures of Kerosene 0.14.5 still in `Kerosene/pricedown/` titles
  use those; without them they are in the menu's font.

## Build

    ./build.sh          # writes target/kerosene/
    ./build.sh check    # the same, then the tests

It fetches Kerosene's source at the commit named in `build.sh`, applies `kerosene.patch` to it, adds `port/` and builds
against `crates/jaxe-mod/include`. Kerosene itself isn't in this repository. It needs git, make and g++ 13 or newer.

The tests are of the crash guard, spawning, a car's handling and plate (against made-up cars, also through Kerosene's undo list), saves, sounds, the clipboard, HTTPS and fonts, then the mod in a stand-in for
jaxe (`port/test/mock_host.cpp`) that opens the menu by key and pad, walks into a page and closes it. Two more in
`port/Makefile` need something extra: `vise-test` an unpacked VISE Linux bundle, `hook-test` jaxe's own mod runtime.

## How it is put together

| Path | What it is |
| --- | --- |
| `kerosene.patch` | the changes to Kerosene's own files |
| `port/compat/` | the Win32 names Kerosene uses, and `__try` / `__except` / `__finally` (`seh.h`) |
| `port/host.cpp` | jaxe's entry point; natives, script fibers, keys, pads, mouse, files, memory |
| `port/overlay.cpp` | ViceHook's drawing functions over jaxe's overlay |
| `port/guard.cpp` | guarded blocks over jaxe's `run_guarded` |
| `port/vehicles.cpp` | a car's own handling, its plate, and traffic that stops for it (after ViceHook, MIT) |
| `port/services.cpp` | the save hold, sounds, the clipboard, folders and HTTPS |
| `port/fonts.cpp` | a theme's fonts, from files or installed (stb_truetype, fontconfig) |
| `port/scripts.cpp` | the game's running scripts, for spawning from a script that can't make vehicles itself |
| `port/vise.cpp` | VISE in the same game |
| `port/midhook.cpp` | hooks in the middle of a routine, over jaxe's detours |
| `port/test/` | the tests |

In Kerosene's source, `KEROSENE_JAXE` marks what differs, and `KEROSENE_GAME_MEMORY` (core.h) the code that reads the
game's memory, which is on for Windows and for jaxe.

## License

Kerosene is MIT (ACDevkit and the Kerosene contributors), and so are `kerosene.patch` and `port/`, except
`port/third_party/stb_truetype.h` (MIT or public domain, Sean Barrett). The built folder has the notices in `licenses/`.
