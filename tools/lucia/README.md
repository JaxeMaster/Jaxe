# Experimental character renderer

This is a local option for the classic Windows launcher. Direct3D 11 draws the launcher preview. During single-player play, VISE supplies the animation landmarks and Jaxe draws the replacement with Direct3D 12 before separate interface planes, the performance panel and VISE menus. The replacement follows Lucia. When playing as Jason, the plugin checks the loaded partner and then the persistent character handle. It verifies Lucia's model before drawing, leaves Jason unchanged and never spawns a partner.

## Build and try

Use the x64 Visual Studio developer shell with the Windows SDK. Run `tools/lucia/build.ps1 -Out <separate-build-folder>` and place the resulting `jaxe-lucia.asi` in the test package's `bin/plugins` folder. Build the matching `jaxe.exe` with `cargo build -p jaxe --release --locked` and use the matching package dependencies. Export the classic launcher with `tools/Export-Launcher.ps1 -OutputPath <package>/jaxe.ps1`. The plugin uses the Windows x64 [VISE ABI](https://github.com/letilav0/VISE/blob/v1.2.6/sdk/include/vise.h). Keep game data and character files outside the repository.

1. Open **Mods → Lucia Replacement** and drop a self-contained humanoid GLB or ZIP. Turn the model and zoom to check the skin and hair. If the optional renderer is unavailable, the basic WPF preview still works.
2. **Save preview** remembers the file. **Use in game (experimental)** separately writes the current model in its rest pose to `character-previews/lucia.jaxerig`. The latter requires all fifteen landmarks, at most 160,000 vertices, 200,000 triangles, 128 parts and 224 MiB of decoded material data. A rigid object must descend from a recognized joint.
3. Enable **Mod menu (VISE)** and use ordinary single-player **Play**. Use SDR, a depth-providing upscaler such as FSR, frame generation off, frame warp off and a full-frame viewport. **Ctrl+F8** toggles the replacement. **Restore default** clears both files and disables the replacement for subsequent launches. Close the game normally before changing or removing the plugin.
4. For offline checks, run `scene-host.exe <absolute-plugin-path> <absolute-package-directory>` and `host.exe <absolute-plugin-path> <absolute-package-directory>` from the plugin build folder with a prepared humanoid rig. The first uses simulated native calls and scene depth with actual Direct3D 12 draws. The second tests the older Direct3D 11 canvas path. Run `tools/test_lucia_replacement.ps1 -Sample <articulated-sample.glb>` for the launcher controls with the matching test sample.

## Rendering and tracking

The launcher opts in with `JAXE_LUCIA_RIG=1`. The plugin registers with `jaxe_character_pass_v2` and accepts the older `jaxe_character_pass_v1` when needed. Jaxe copies a supported depth plane at the upscaler dispatch and retains that frame's resources until rendering completes. The plugin projects the skinned mesh with the final camera, compares fragment distance with the captured scene depth and resolves four samples per pixel at the output resolution. With v2, the plugin can reuse the previous depth-tested image during a brief depth loss or pause. This uses additional GPU memory and bandwidth. Check for `scene depth renderer ready` in the VISE log and `character pass recorded with scene depth` in the runner log.

The importer preserves eight weights per vertex and recognizes finger chains such as `RightHandIndex1` through `RightHandIndex3` below a mapped wrist. The thumb uses two joints. A hand without a complete set uses its wrist. Existing fifteen-joint exports still work. Select **Use in game (experimental)** again to include finger data from the saved model.

During vehicle entry and exit, the scene pass continues to sample the body pose. It limits seated crown height without measuring the actual roof. For a controlled rider the plugin compares the current pelvis with the last rendered position. It uses the latter only when it moves and better matches the previous seat position relative to the camera. Look for `aligned seated pose to rendered pelvis` in the VISE log. If that sample is unavailable, the plugin still filters alternating motion. A camera cut resets the filter.

The plugin uses neck and lip positions or head rotation when available. The face remains in the imported expression. The game controls weapons, cigarettes and other props. Exact contact depends on the imported face, matching bone names and the current pose.

Health loss with a reported damage bone can add up to four marks on the imported surface. These estimate a body region. They cannot reproduce the exact impact point or native damage decals. Healing can clear the marks.

## Limits and recovery

The depth copy supports single-sample 32-bit depth up to 4096 × 2160 before upscaling. Thin edges, transparent surfaces that omit depth, and interface elements already baked into the scene can still overlap incorrectly. The character uses separate lighting. Native shadow maps, reflections, wardrobe changes and facial animation are unsupported. The shadow projects onto an estimated horizontal surface, holds the takeoff height during a jump and stops in vehicles. It can miss steps, drops, slopes and changing local light.

The plugin hides the original after two successful recordings. Missing depth, unsupported presentation modes, a stale draw, a cutscene, a player switch or a missing body pose can restore the original player. The script tick handles restoration. Forced plugin unloading can prevent that tick, in which case restart the game.

Older runners without the registration export use the VISE canvas fallback. That fallback can appear through scenery, has limited resolution, tracks only the controlled player and suspends in vehicles or when the menu opens. Use the paired runner and plugin for the scene pass. Neither path changes the separate pause portrait.

Offline tests cannot establish the live result. Verify a close-up and camera orbit, a foreground railing and pedestrian, F1 and VISE, pause and resume, phone use, smoking, aiming, a slung weapon, damage, jumping and landing, and entering, driving and exiting a vehicle. Switch to Jason with Lucia nearby, check for `tracking partner`, move out of range and switch back. Verify that Jason stays visible throughout.
