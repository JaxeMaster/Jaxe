// vise.cpp with the real VISE: a made-up game image that VISE takes for 1.0.2.1, its hook moved, then jaxe's in its place.
//   LD_PRELOAD=<vise>/libvise_core.so VISE_ROOT_DIR=<vise> VISE_LINUX_SKIP_TLS_CHECK=1 ./out/vise_test
#include "../host.h"
#include <windows.h>
#include "main.h"
#include "run_guarded.h"
#include <cstdio>
#include <cstring>
#include <dlfcn.h>
#include <sys/mman.h>
#include <thread>
#include <unistd.h>

namespace {
jaxe_host_api_t g_api{};
int g_bad = 0;
void expect(bool ok, const char* what) { printf("%s: %s\n", ok ? "ok" : "FAILED", what), g_bad += !ok; }
constexpr size_t kImage = 184995840, kEntry = 0x3DE2550;
const uint8_t kHead[19] = {0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0xD8, 0x04, 0x00, 0x00};
uint64_t g_ran = 0, g_ticks = 0;
void __attribute__((ms_abi)) jaxeTick(void*) { ++g_ticks, kj::vise::tick(); }
struct Status { uint32_t size; int32_t state; uint32_t plugins, failed; uint64_t base, ticks; uint32_t luau, zero; };
Status vise() {
    Status s{};
    s.size = sizeof s;
    if (const auto ask = reinterpret_cast<int (*)(Status*)>(dlsym(RTLD_DEFAULT, "vise_core_get_status"))) ask(&s);
    return s;
}
uint8_t* put(uint8_t* p, std::initializer_list<int> b) { for (int x : b) *p++ = uint8_t(x); return p; }
uint8_t* put64(uint8_t* p, uint64_t v) { memcpy(p, &v, 8); return p + 8; }
}  // namespace
namespace kj {
const jaxe_host_api_t* host() { return &g_api; }
void noteFault(uint32_t sig, uintptr_t at) { printf("FAILED: fault %u at %lx\n", sig, at), ++g_bad; }
int patchPaused(const Patch* p, size_t n) {
    for (size_t i = 0; i < n; ++i) if (p[i].expected && memcmp(reinterpret_cast<void*>(p[i].at), p[i].expected, p[i].n)) return -3;
    for (size_t i = 0; i < n; ++i) {
        auto* page = reinterpret_cast<void*>(p[i].at & ~0xFFFull);
        mprotect(page, 0x2000, PROT_READ | PROT_WRITE | PROT_EXEC);
        memcpy(reinterpret_cast<void*>(p[i].at), p[i].bytes, p[i].n);
        mprotect(page, 0x2000, PROT_READ | PROT_EXEC);
    }
    return 0;
}
}  // namespace kj

int main(int argc, char** argv) {
    const bool late = argc > 1 && !strcmp(argv[1], "late");  // the image appears only as Kerosene starts: it has to wait for VISE
    installGuard();
    auto* m = static_cast<uint8_t*>(mmap(nullptr, kImage, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0));
    uint8_t* e = m + kEntry;
    if (argc > 1 && !strcmp(argv[1], "far"))  // no room within a jump's reach, as in the real game: VISE's other kind of jump
        for (uintptr_t at = uintptr_t(m) - 0x80000000ull; at < uintptr_t(m) + kImage + 0x80000000ull; at += 0x10000) {
            const auto take = [](uintptr_t page, size_t n) {
                return mmap(reinterpret_cast<void*>(page), n, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE | MAP_FIXED_NOREPLACE, -1, 0) != MAP_FAILED;
            };
            if (!take(at, 0x10000)) for (uintptr_t one = at; one < at + 0x10000; one += 0x1000) take(one, 0x1000);
        }
    memcpy(e, kHead, 19);
    uint8_t* p = put(e + 19, {0x48, 0xB8});  // the routine's rest: ++g_ran, then out
    p = put64(p, reinterpret_cast<uint64_t>(&g_ran));
    put(p, {0x48, 0xFF, 0x00, 0x48, 0x81, 0xC4, 0xD8, 0x04, 0x00, 0x00, 0x5B, 0x5D, 0x5F, 0x5E, 0x41, 0x5C, 0x41, 0x5D, 0x41, 0x5E, 0x41, 0x5F, 0xC3});
    const auto u32 = [&](size_t at, uint32_t v) { memcpy(m + at, &v, 4); };
    const auto u16 = [&](size_t at, uint16_t v) { memcpy(m + at, &v, 2); };
    u16(0, 0x5A4D), u32(0x3C, 0x80), u32(0x80, 0x4550), u16(0x84, 0x8664), u16(0x86, 1), u32(0x88, 1794606036u), u16(0x94, 0xF0), u16(0x96, 0x22);
    u16(0x98, 0x20B), u32(0x98 + 32, 0x1000), u32(0x98 + 36, 0x200), u32(0x98 + 56, kImage), u32(0x98 + 60, 0x400), u32(0x98 + 108, 16);
    memcpy(m + 0x188, ".text", 5), u32(0x188 + 8, kImage - 0x1000), u32(0x188 + 12, 0x1000), u32(0x188 + 36, 0x60000020);
    mprotect(m + 0x1000, kImage - 0x1000, PROT_READ | PROT_EXEC);
    g_api.size = sizeof g_api, g_api.title_base = uintptr_t(m), g_api.title_image_size = kImage, g_api.title_timestamp = 1794606036u;
    g_api.log = [](uintptr_t, jaxe_log_level_t, jaxe_utf8_t t) { printf("log: %.*s\n", int(t.len), t.data); };
    g_api.memory.is_readable = [](uintptr_t at, size_t n) { unsigned char v[4]; return mincore(reinterpret_cast<void*>(at & ~0xFFFull), n, v) == 0; };
    g_api.memory_ext.run_guarded = runGuarded;
    std::thread([] {}).join();  // VISE starts with the first thread
    if (!late) for (int i = 0; i < 500 && memcmp(e, kHead, 19) == 0; ++i) usleep(20000);
    printf("entry before: %02x %02x, VISE state %d\n", e[0], e[1], vise().state);
    const bool there = vise().state > 0;
    kj::vise::room();
    expect(memcmp(e, kHead, 19) == 0, "the entry holds the game's own bytes: jaxe can hook it");
    // As jaxe does: the entry jumps to a stub that ticks, runs the entry's instructions and goes on.
    auto* s = static_cast<uint8_t*>(mmap(nullptr, 4096, PROT_READ | PROT_WRITE | PROT_EXEC, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0));
    uint8_t* q = put(s, {0x51, 0x48, 0x83, 0xEC, 0x20, 0x48, 0xB8});
    q = put64(q, reinterpret_cast<uint64_t>(&jaxeTick));
    q = put(q, {0xFF, 0xD0, 0x48, 0x83, 0xC4, 0x20, 0x59});
    memcpy(q, kHead, 19);
    q = put(q + 19, {0xFF, 0x25, 0, 0, 0, 0});
    put64(q, uint64_t(e) + 19);
    uint8_t jump[19];
    memset(jump, 0x90, 19), put64(put(jump, {0xFF, 0x25, 0, 0, 0, 0}), uint64_t(s));
    const kj::Patch hook{uintptr_t(e), kHead, jump, 19};
    expect(kj::patchPaused(&hook, 1) == 0, "jaxe's hook goes in");
    const uint64_t before = vise().ticks;
    for (int i = 0; i < 300; ++i) reinterpret_cast<void(__attribute__((ms_abi))*)(void*)>(e)(nullptr), usleep(4000);
    const Status v = vise();
    printf("game routine %lu, mod ticks %lu, VISE ticks %lu, plugins %u, luau %u\n", g_ran, g_ticks, v.ticks - before, v.plugins, v.luau);
    expect(g_ran == 300 && g_ticks == 300, "the game's routine runs once a call, and the mods' tick with it");
    expect(!there || v.ticks - before > 30, "VISE has its frames");
    memcpy(jump, e, 19);
    kj::vise::close();
    expect(memcmp(e, jump, 19) == 0, "closing leaves jaxe's hook alone");
    printf(g_bad ? "vise_test: %d FAILED\n" : "vise_test: ok\n", g_bad);
    fflush(stdout);
    _exit(g_bad != 0);
}
