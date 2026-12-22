// Pulse: a greeting when the title starts, then a log line every 30 seconds.
#include <jaxe_mod.hpp>

static uint32_t pulse() {
    static bool first = true;
    if (first) {
        jaxe::notify("Pulse  /  Running on the script thread");
        first = false;
    }
    jaxe::log("[Pulse] tick");
    return 30000;
}

JAXE_TICK(pulse)
