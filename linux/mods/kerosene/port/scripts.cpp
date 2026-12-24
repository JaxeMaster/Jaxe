// The game's running scripts, as jaxe enters each: for what only some of their programs have (src/spawn.cpp).
#include "host.h"

#include <windows.h>
#include "main.h"

#include <algorithm>
#include <vector>

namespace {
constexpr size_t kMost = 512;
std::vector<uint64_t> g_programs;
ULONGLONG g_until = 0;
bool g_asked = false;

uint64_t read(uint64_t at) {
    uint64_t v = 0;
    return at > 0x10000 && kj::host()->memory.read(at, reinterpret_cast<uint8_t*>(&v), 8) ? v : 0;
}
// Before each script runs, on its own thread of the game. True: jaxe shows the frame's other scripts too.
bool onScript(uintptr_t, uintptr_t thread, uint32_t) {
    if (GetTickCount64() > g_until) return false;
    const uint64_t frame = read(thread + 0x48), program = frame ? read(frame + 8) : 0;  // the script machine's current frame
    if (program && g_programs.size() < kMost && std::find(g_programs.begin(), g_programs.end(), program) == g_programs.end())
        g_programs.push_back(program);
    return true;
}
}  // namespace

namespace kj {
const std::vector<uint64_t>& scriptPrograms() {
    const ULONGLONG now = GetTickCount64();
    if (now > g_until) g_programs.clear();  // a new search: scripts have come and gone since
    g_until = now + 250;
    if (!g_asked) {
        g_asked = true;
        if (!host()->memory_ext.register_script_observer(host()->memory_ext.ctx, &onScript, 0))
            host()->log(host()->ctx, JAXE_LOG_WARN, JAXE_UTF8_LIT("jaxe doesn't show the game's scripts: some spawns can't work"));
    }
    return g_programs;
}
}  // namespace kj
