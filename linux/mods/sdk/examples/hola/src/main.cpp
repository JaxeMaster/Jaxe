// Hola: a greeting, then a banner at the top right for 300 frames, from a script.
#include <jaxe_mod.hpp>

static void hola() {
    jaxe::log("Hola started on the script thread");
    jaxe::notify("Hello from a native Jaxe mod");
    for (int frame = 0; frame < 300; ++frame) {
        jaxe::rect(.725f, .035f, .25f, .052f, 0x19122CEB);
        jaxe::rect(.725f, .035f, .002f, .052f, 0xFF5CB1FF);
        jaxe::text("Jaxe   /   Example mod", .85f, .047f, .02f, 0xFFFAFFFF, 1);
        if (!jaxe::wait(0))
            return;
    }
}

JAXE_SCRIPT(hola)
