// src/spawn.cpp when jaxe runs Kerosene in a script that can't make vehicles: made-up scripts and programs, the game's
// thread block, and a create native that takes only the lender's token. Links all of Kerosene.
#include "../host.h"
#include <windows.h>
#include "main.h"
#include "../../src/kerosene.h"
#include <asm/prctl.h>
#include <cstdio>
#include <cstring>
#include <sys/mman.h>
#include <sys/syscall.h>
#include <safetyhook.hpp>
#include <unistd.h>

extern "C" bool jaxe_mod_entry(const jaxe_host_api_t*, jaxe_mod_callbacks_t*);
namespace {
int g_bad = 0;
void expect(bool ok, const char* what) { printf("%s: %s\n", ok ? "ok" : "FAILED", what), g_bad += !ok; }
constexpr size_t kImage = 256u << 20;
constexpr uint64_t kVehicle = 0xB160382E3F59FF92ull, kCreate = 0xE964952958DEF7B3ull;
uint8_t* g_image;
alignas(16) uint8_t g_teb[0x100], g_block[0x2000], g_heap[0x2000], g_threads[4][0x400], g_frames[4][0x100], g_task[0x100];
uint64_t g_slots[128], g_handles[64];
jaxe_script_observer_fn g_observer = nullptr;
uint32_t g_frame = 0;
int g_creates = 0, g_shown = 0, g_hits = 0;
bool g_busy = false;  // a game thread is in the way of every patch
uint64_t g_from = 0, g_token = 0;

struct Program { alignas(16) uint8_t b[0x200]; uint8_t ranges[4][24]; uint8_t module[0x100]; uint8_t types[8][136]; };
Program g_programs[4];
template <class T> void put(void* at, size_t off, T v) { memcpy(static_cast<uint8_t*>(at) + off, &v, sizeof v); }
uint64_t u(const void* p) { return reinterpret_cast<uint64_t>(p); }
void make(int i, uint32_t name, uint32_t first, uint64_t type) {
    Program& p = g_programs[i];
    put(p.b, 0x10, name), put(p.b, 0x144, uint32_t(1)), put(p.b, 0x148, u(p.ranges));
    put(p.ranges[0], 0, u(p.module)), put(p.ranges[0], 0x10, first), put(p.ranges[0], 0x14, first + 8);
    put(p.module, 0x30, u(p.types));
    for (int t = 0; t < 8; ++t) put(p.types[t], 0x10, uint64_t(0x1111 + t));
    if (type) put(p.types[5], 0x10, type);
}
void stub(size_t rva, const void* to) {
    uint8_t* s = g_image + rva;
    s[0] = 0x48, s[1] = 0xB8, put(s, 2, u(to)), s[10] = 0xFF, s[11] = 0xE0;
}
uint64_t __attribute__((ms_abi)) programOf(uint64_t thread) { return *reinterpret_cast<uint64_t*>(*reinterpret_cast<uint64_t*>(thread + 0x48) + 8); }
void __attribute__((ms_abi)) pin(uint64_t* holder, uint64_t task) { holder[0] = 0x10, g_handles[1] = task | 1ull << 56; }
void __attribute__((ms_abi)) unpin(uint64_t* holder, void*) { holder[0] = 0; }
void frame() {
    ++g_frame;
    for (int t = 1; g_observer && t < 4; ++t) {
        put(g_block, 0x1478, u(g_threads[t]));
        const bool more = g_observer(0, u(g_threads[t]), g_frame);
        g_shown += more;
        if (!more) break;
    }
    put(g_block, 0x1478, u(g_threads[0]));
}
}  // namespace

int main() {
    char dir[] = "/tmp/kjspawnXXXXXX";
    if (!mkdtemp(dir)) return 2;
    g_image = static_cast<uint8_t*>(mmap(nullptr, kImage, PROT_READ | PROT_WRITE | PROT_EXEC, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0));
    put(g_image, 0x3C, uint32_t(0x80)), put(g_image, 0x80 + 0x18 + 0x38, uint32_t(kImage));
    stub(0x10000, reinterpret_cast<void*>(&programOf)), stub(0x381A110, reinterpret_cast<void*>(&pin)), stub(0x205D410, reinterpret_cast<void*>(&unpin));
    put(g_image, 0x20000 + 0x20, u(g_image + 0x10000));  // the script thread's routines
    put(g_teb, 0x58, u(g_slots)), g_slots[0] = u(g_block);
    put(g_block, 0x1470, u(g_heap)), put(g_heap, 0x1610, u(g_handles)), put(g_heap, 0x161C, uint32_t(8));
    make(0, 0xB407AF85u, 100, 0), make(1, 0x1, 200, 0), make(2, 0x2, 300, 0), make(3, 0x3, 400, kVehicle);
    for (int t = 0; t < 4; ++t) put(g_threads[t], 0, u(g_image + 0x20000)), put(g_threads[t], 0x48, u(g_frames[t])), put(g_frames[t], 8, u(g_programs[t].b));
    put(g_block, 0x1478, u(g_threads[0]));
    put(g_task, 0x10, uint64_t(5) << 16), put(g_task, 0x28, uint64_t(0xABC)), put(g_task, 0x30, uint64_t(1));

    static jaxe_host_api_t h{};
    h.abi_version = JAXE_MOD_ABI_VERSION, h.size = sizeof h;
    h.title_base = u(g_image), h.title_image_size = uint32_t(kImage), h.title_timestamp = 1794606036u;
    h.mod_dir = h.data_dir = {reinterpret_cast<const uint8_t*>(dir), strlen(dir)}, h.mod_id = JAXE_UTF8_LIT("kerosene");
    h.log = [](uintptr_t, jaxe_log_level_t, jaxe_utf8_t m) { printf("log: %.*s\n", int(m.len), m.data); };
    h.natives.exists = [](uint64_t) { return true; };
    h.natives.on_script_thread = [] { return true; };
    h.natives.invoke = [](uint64_t id, const uint64_t* a, size_t n, uint64_t* r, size_t) {
        if (id == kCreate) ++g_creates, g_from = programOf(u(g_threads[0])), g_token = n ? a[n - 1] : 0, r[0] = u(g_task);
        return true;
    };
    h.memory.read = [](uintptr_t at, uint8_t* out, size_t n) { return memcpy(out, reinterpret_cast<void*>(at), n), true; };
    h.memory.is_readable = [](uintptr_t at, size_t) { unsigned char v[2]; return mincore(reinterpret_cast<void*>(at & ~0xFFFull), 1, v) == 0; };
    h.memory_ext.register_script_observer = [](uintptr_t, jaxe_script_observer_fn cb, uintptr_t) { return g_observer = cb, uint64_t(1); };
    h.regions.query = [](uintptr_t, uintptr_t at, jaxe_memory_region_t* r) {
        unsigned char v[2];
        const uintptr_t page = at & ~uintptr_t(0xFFF);
        const bool ok = mincore(reinterpret_cast<void*>(page), 1, v) == 0;
        r->base = page, r->allocation_base = ok ? page : 0, r->region_size = 0x1000, r->state = ok ? JAXE_MEM_COMMIT : JAXE_MEM_FREE;
        r->protect = ok ? 4 : 0, r->allocation_protect = r->protect, r->kind = ok ? JAXE_MEM_PRIVATE : 0, r->owner = ok ? JAXE_REGION_OWNER_TITLE : 0;
        return true;
    };
    h.fibers.wait = [](uintptr_t, double) { return frame(), usleep(2000), true; };
    h.fibers.spawn = [](uintptr_t, void (*)(uintptr_t), uintptr_t) { return uint64_t(1); };
    h.keyboard.scan_code = [](uintptr_t, uint8_t) { return decltype(h.keyboard.scan_code(0, 0))(0); };
    h.code.near_alloc = [](uintptr_t, size_t, uint32_t) { return u(g_image + 0x40000); };
    h.code.patch_paused = [](uintptr_t, const jaxe_code_patch_t* p, size_t n, uint32_t) {
        if (g_busy) return JAXE_CODE_BUSY;
        for (size_t i = 0; i < n; ++i) memcpy(reinterpret_cast<void*>(p[i].addr), p[i].bytes, p[i].len);
        return JAXE_CODE_OK;
    };
    h.input_ext.set_pad_keys = [](uintptr_t, bool) {};
    jaxe_mod_callbacks_t cb{};
    cb.size = sizeof cb;
    if (!jaxe_mod_entry(&h, &cb)) return puts("FAILED: entry"), 1;
    syscall(SYS_arch_prctl, ARCH_SET_GS, g_teb);

    // The script the game is running, and the id natives find it by
    static uint8_t instance[0x400];
    put(instance, 0x348, uint32_t(14)), put(g_threads[0], 8, u(instance));
    uint32_t id = 0;
    const auto idNow = [&] { return memcpy(&id, g_block + 0xF38, 4), id; };
    vspawn::claimScript(u(g_threads[0]));
    expect(idNow() == 14 && vspawn::scriptIdWas() == 0, "a script the game has no id for gets its own");
    put(g_block, 0xF38, uint32_t(14));
    vspawn::claimScript(u(g_threads[0]));
    expect(idNow() == 14 && vspawn::scriptIdWas() == 14, "one that has it keeps it");
    put(g_block, 0xF38, uint32_t(3));
    vspawn::claimScript(u(g_threads[1]));
    expect(idNow() == 3, "nothing is written when the game says another script runs");

    // The script thread stands (the pause menu) while keys go on: hundreds of repeats, then the release
    cb.on_key(cb.user, 'W', true, 0, 0);
    cb.tick(cb.user, 1, 0, true);
    const bool was = ui::keyDown('W');
    for (int i = 1; i < 2000; ++i) cb.on_key(cb.user, 'W', true, uint16_t(i), 0);
    for (int i = 0; i < 2000; ++i) cb.on_key(cb.user, 'Q', i % 2 == 0, 0, 0);
    cb.on_key(cb.user, 'W', false, 0, 0);
    cb.tick(cb.user, 2, 0, true);
    expect(was && !ui::keyDown('W') && !ui::keyDown('Q'), "a key let go during a long pause isn't held after it");

    // A hook on a call whose bytes couldn't go back (a thread stood in them), then set again
    uint8_t* site = g_image + 0x30000;
    const uint8_t code[] = {0x48, 0x83, 0xEC, 0x28, 0xE8, 0xF7, 0, 0, 0, 0x48, 0x83, 0xC4, 0x28, 0xC3};  // sub rsp,28h; call +0x100; add rsp,28h; ret
    memcpy(site, code, sizeof code), site[0x100] = 0xC3;
    const auto run = [&] { reinterpret_cast<void(__attribute__((ms_abi))*)()>(site)(); };
    const auto hook = [&] { return safetyhook::create_mid(u(site + 4), [](SafetyHookContext&) { ++g_hits; }); };
    SafetyHookMid mid = hook();
    run();
    expect(mid && g_hits == 1, "a hooked call runs the hook, then the routine");
    g_busy = true, mid.reset(), run();
    expect(g_hits == 1, "taken off while a thread is in the way: the hook runs no more");
    mid = hook(), alarm(5), run(), alarm(0);
    expect(mid && g_hits == 2, "and set again there: it runs once");
    g_busy = false, mid.reset(), run();
    expect(g_hits == 2 && !memcmp(site, code, sizeof code), "the game's bytes are back");

    char say[] = "Couldn't spawn it (ViceHook.log), see ViceHook.log";
    kj::ownLogName(say);
    expect(!strcmp(say, "Couldn't spawn it (kerosene.log), see kerosene.log"), "messages name jaxe's log");

    Vehicle v;
    std::string why;
    const bool made = vspawn::vehicle(0x1234, Vector3{1, 2, 3}, 0.f, &v, &why);
    if (!made) printf("why: %s\n", why.c_str());
    expect(made && v.a == 0xABC, "a vehicle from a script that can't make one");
    expect(g_creates == 1 && g_from == u(g_programs[3].b) && g_token == 405, "the create ran once, with the lender and its token");
    expect(programOf(u(g_threads[0])) == u(g_programs[0].b), "the script has its own program again");
    expect(vspawn::program() == 0xB407AF85u, "whose name the log can say");
    g_from = 0;
    expect(vspawn::vehicle(0x1234, Vector3{1, 2, 3}, 0.f, &v, &why) && g_creates == 2, "the next one");
    for (int i = 0; i < 200; ++i) frame(), usleep(2000);
    g_shown = 0, frame();
    expect(g_shown == 0, "the scripts aren't looked at once nothing asks");
    // The lender's script ends and its memory holds something else; another script has the type.
    put(g_programs[3].types[5], 0x10, uint64_t(7)), put(g_programs[2].types[6], 0x10, kVehicle);
    expect(vspawn::vehicle(0x1234, Vector3{1, 2, 3}, 0.f, &v, &why) && g_from == u(g_programs[2].b) && g_token == 306, "another lender when the first is gone");
    put(g_programs[2].types[6], 0x10, uint64_t(7));
    expect(!vspawn::vehicle(0x1234, Vector3{1, 2, 3}, 0.f, &v, &why) && g_creates == 3, "none left: refused, nothing called");
    printf(g_bad ? "spawn_test: %d FAILED\n" : "spawn_test: ok\n", g_bad);
    fflush(stdout);
    _exit(g_bad != 0);
}
