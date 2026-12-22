// @NAME@: a script on the title's script thread.
// To ship it with a name, an icon and a README, see Install in the SDK README (mods/sdk/README.md).
#include <jaxe_mod.hpp>

// The host starts this once the title runs. Porting a mod that has its own loop? Declare that
// function here instead (void ScriptMain();) and keep JAXE_SCRIPT below.
void ScriptMain() {
    jaxe::notify("@NAME@ loaded");
    do {
        // Your work for this frame. Natives are called from here, for example:
        //   uint64_t out[4];
        //   if (jaxe::invoke(jaxe::native("PLAYER::PLAYER_PED_ID"), {}, out)) { ... }
    } while (jaxe::wait(0));
}

JAXE_SCRIPT(ScriptMain)
