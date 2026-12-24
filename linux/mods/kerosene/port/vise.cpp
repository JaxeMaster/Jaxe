// VISE (github.com/letilav0/VISE, MIT) beside Kerosene. jaxe can start the game with VISE preloaded; both want the entry of
// the game's script interpreter. When VISE's jump is there first, jaxe finds code it doesn't know and drops every native mod.
//
// Mods are opened before jaxe takes that entry and before any of the game's threads run, so there is a moment to sort it out:
//   1. room(): VISE's jump comes off the entry (the game's own bytes go back) and jaxe installs its hook as if alone.
//      VISE's copy of the entry's instructions, which its hook runs to go on into the game, becomes a plain return.
//   2. tick(): each frame, on the script thread jaxe ticks mods on, VISE's hook is called. With nothing left to run in the
//      game it only does its own work: its frame, its plugins and its Luau scripts.
// Only VISE's own hook, its bytes checked one by one, is moved; anything unknown stays as it is and the log says so.
#include "host.h"

#include <windows.h>
#include "main.h"

#include <cstring>
#include <dlfcn.h>
#include <sys/mman.h>
#include <thread>
#include <chrono>

#include "compat/seh.h"

namespace {
constexpr uintptr_t kEntry = 0x3DE2550;        // 1.0.2.1: the script interpreter, as in jaxe's script_hook.rs and VISE's profile
constexpr uint32_t kStamp = 1794606036u;
constexpr size_t kHeadLen = 19;
constexpr uint8_t kHead[kHeadLen] = {0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0xD8, 0x04, 0x00, 0x00};
constexpr auto kWait = std::chrono::seconds(15);  // for VISE to hook the entry: it reads the natives and loads its plugins first

using Hook = void(__fastcall*)(void*);
Hook g_hook = nullptr;
uint8_t* g_copy = nullptr;       // VISE's copy of the entry's instructions
uint8_t g_jump[kHeadLen];        // VISE's jump, to put back if jaxe never comes
int g_faults = 0;

void say(jaxe_log_level_t level, const std::string& line) {
    kj::host()->log(kj::host()->ctx, level, {reinterpret_cast<const uint8_t*>(line.data()), line.size()});
}
uint8_t* entry() { return reinterpret_cast<uint8_t*>(kj::host()->title_base + kEntry); }
uint64_t absolute(const uint8_t* at) {  // jmp [rip+0] and its address, or 0
    static const uint8_t op[6] = {0xFF, 0x25};
    uint64_t to = 0;
    if (memcmp(at, op, 6) == 0) memcpy(&to, at + 6, 8);
    return to;
}
bool readable(uintptr_t at, size_t n) { return kj::host()->memory.is_readable(at, n); }

// Where VISE's jump at the entry leads, or null when the bytes aren't a whole jump of its.
Hook hookAt(const uint8_t* site) {
    const auto padded = [&](size_t from) {
        for (size_t i = from; i < kHeadLen; ++i) if (site[i] != 0x90) return false;
        return true;
    };
    uint64_t to = 0;
    if (site[0] == 0xFF && padded(14)) {
        to = absolute(site);
    } else if (site[0] == 0xE9 && padded(5)) {  // by way of a jump in VISE's own page near the game
        int32_t rel;
        memcpy(&rel, site + 1, 4);
        const uintptr_t relay = uintptr_t(site) + 5 + intptr_t(rel);
        if (readable(relay, 14)) to = absolute(reinterpret_cast<const uint8_t*>(relay));
    }
    Dl_info in{};
    if (!to || !dladdr(reinterpret_cast<void*>(to), &in) || !in.dli_fname) return nullptr;
    const char* name = strrchr(in.dli_fname, '/');
    return strcmp(name ? name + 1 : in.dli_fname, "libvise_core.so") ? nullptr : reinterpret_cast<Hook>(to);
}
// VISE's copy starts a page of its own: the entry's instructions, then a jump to what follows them in the game.
uint8_t* copyOf(const uint8_t* site) {
    FILE* maps = fopen("/proc/self/maps", "re");
    if (!maps) return nullptr;
    uint8_t* found = nullptr;
    int many = 0;
    char line[4352];
    while (fgets(line, sizeof line, maps)) {
        unsigned long from = 0, to = 0, off = 0, ino = 0;
        char prot[8] = {}, dev[16] = {};
        if (sscanf(line, "%lx-%lx %7s %lx %15s %lu", &from, &to, prot, &off, dev, &ino) != 6 || ino || strncmp(prot, "r-x", 3)) continue;
        if (strstr(line, "[v")) continue;  // [vdso], [vsyscall]
        for (unsigned long p = from; p + 0x1000 <= to; p += 0x1000) {
            auto* b = reinterpret_cast<uint8_t*>(p);
            if (!readable(p, 64) || memcmp(b, kHead, kHeadLen) || absolute(b + kHeadLen) != uintptr_t(site) + kHeadLen) continue;
            found = b, ++many;
        }
    }
    fclose(maps);
    return many == 1 ? found : nullptr;
}
bool setCopy(uint8_t first) {
    if (mprotect(g_copy, 0x1000, PROT_READ | PROT_WRITE | PROT_EXEC)) return false;
    *g_copy = first;
    mprotect(g_copy, 0x1000, PROT_READ | PROT_EXEC);
    return true;
}
int viseState() {  // VISE's vise_core_get_status: 0 stopped, 1 waiting for the game, 2 running, 3 failed; -1 not loaded
    struct Status { uint32_t size; int32_t state; uint8_t rest[32]; } s{};
    const auto ask = reinterpret_cast<int (*)(Status*)>(dlsym(RTLD_DEFAULT, "vise_core_get_status"));
    s.size = sizeof s;
    return ask && ask(&s) ? s.state : -1;
}
}  // namespace

namespace kj::vise {
// From jaxe_mod_entry.
void room() {
    const jaxe_host_api_t* h = host();
    if (h->title_timestamp != kStamp || h->title_image_size < kEntry + kHeadLen || viseState() < 0) return;
    const uint8_t* site = entry();
    if (!readable(uintptr_t(site), kHeadLen)) return;
    // Not there yet: VISE would write its jump while jaxe looks at the entry, or find jaxe's and go without the game's thread.
    const auto until = std::chrono::steady_clock::now() + kWait;
    int after = 0;  // looks since VISE said it runs
    while (memcmp(site, kHead, kHeadLen) == 0 && std::chrono::steady_clock::now() < until) {
        const int state = viseState();
        if (state == 0 || state == 3 || (state == 2 && ++after > 50)) break;
        std::this_thread::sleep_for(std::chrono::milliseconds(20));
    }
    if (memcmp(site, kHead, kHeadLen) == 0) {
        say(JAXE_LOG_WARN, "VISE is loaded but hasn't hooked the game: Kerosene goes on without waiting for it");
        return;
    }
    std::this_thread::sleep_for(std::chrono::milliseconds(50));  // VISE's write and what it does right after it
    const Hook hook = hookAt(site);
    if (!hook) {
        say(JAXE_LOG_WARN, "VISE is loaded and the game's script code is already changed, not by a VISE hook Kerosene knows: left as it is");
        return;
    }
    g_copy = copyOf(site);
    memcpy(g_jump, site, kHeadLen);
    if (!g_copy || !setCopy(0xC3)) {
        g_copy = nullptr;
        say(JAXE_LOG_WARN, "VISE's hook isn't put together as Kerosene knows it: left as it is. If no mod loads, switch VISE off");
        return;
    }
    const Patch p{uintptr_t(site), g_jump, kHead, kHeadLen};
    if (patchPaused(&p, 1)) {
        setCopy(kHead[0]);
        g_copy = nullptr;
        say(JAXE_LOG_WARN, "VISE's hook couldn't be moved. If no mod loads, switch VISE off");
        return;
    }
    g_hook = hook;
    say(JAXE_LOG_INFO, "VISE runs too: Kerosene moved its hook out of jaxe's way and runs it each frame");
}
// Script thread, every frame.
void tick() {
    if (!g_hook) return;
    __try {
        g_hook(nullptr);
    }
    __except (EXCEPTION_EXECUTE_HANDLER) {
        if (++g_faults >= 3) {
            g_hook = nullptr;
            say(JAXE_LOG_ERROR, "VISE's frame failed three times: not run again until the game restarts");
        }
    }
}
// The mod closes. When jaxe never took the entry, VISE gets it back.
void close() {
    if (!g_copy) return;
    g_hook = nullptr;
    if (memcmp(entry(), kHead, kHeadLen)) return;
    const Patch p{uintptr_t(entry()), kHead, g_jump, kHeadLen};
    if (setCopy(kHead[0])) patchPaused(&p, 1);
    g_copy = nullptr;
}
}  // namespace kj::vise
