// vehicles.cpp against a made-up game: the routines' bytes where 1.0.2.1 has them, a car with every part it reads, a second
// car, one that isn't there and one whose memory is gone. Built a second time with KJ_ALL (undo_test) it has all of Kerosene in it,
// and values go through src/undo.cpp as the Handling Tuner's do.
#include "../host.h"
#include <windows.h>
#include "main.h"
#include "run_guarded.h"
#include <cmath>
#include <cstdio>
#include <cstring>
#include <safetyhook.hpp>
#include <string>
#include <sys/mman.h>
#include <unistd.h>

namespace {
int g_bad = 0;
void expect(bool ok, const char* what) { printf("%s: %s\n", ok ? "ok" : "FAILED", what), g_bad += !ok; }
constexpr size_t kImage = 256u << 20;
uint8_t* g_image;
jaxe_host_api_t h{};
template <class T> void put(void* at, size_t off, T v) { memcpy(static_cast<uint8_t*>(at) + off, &v, sizeof v); }
template <class T> T get(const void* at, size_t off) { T v; memcpy(&v, static_cast<const uint8_t*>(at) + off, sizeof v); return v; }
void code(uint32_t rva, const std::string& s) { memcpy(g_image + rva, s.data(), s.size()); }
#define LIT(s) std::string(s, sizeof(s) - 1)
void call(uint32_t at, uint32_t to) { put(g_image, at, int32_t(to - (at + 4))); }  // the rel32 at
void stub(uint32_t rva, const void* to) { code(rva, LIT("\x48\xB8")), put(g_image, rva + 2, uint64_t(to)), code(rva + 10, LIT("\xFF\xE0")); }

struct Car {
    alignas(16) uint8_t obj[0x100], comp[0x200], data[0x100], store[0x40], chassis[0x200], phys[0x300], link[0x40], wheel[4][0xC00], render[0x530];
    float gears[7];
    uint64_t recs[2], vt[2];
    bool there, drawn;
};
Car g_cars[2];
uint8_t* g_descriptor[0x20];
Car* of(uint32_t id) { const uint32_t i = id & 0x1FFFF; return i < 2 && g_cars[i].there ? &g_cars[i] : nullptr; }
uint8_t* __fastcall lookup(const Entity* e) { return e->a == 9 ? reinterpret_cast<uint8_t*>(0x7770000) : e->a - 1 < 2 && g_cars[e->a - 1].there ? g_cars[e->a - 1].obj : nullptr; }
bool g_noComp = false;            // the first car's component is out of reach for now
uint8_t* g_otherComp = nullptr;   // or it's another one
uint8_t __fastcall has(uint32_t id) { return of(id) != nullptr && !(g_noComp && of(id) == g_cars); }
uint8_t* __fastcall comp(uint32_t id) { return g_otherComp && of(id) == g_cars ? g_otherComp : of(id)->comp; }
uint8_t* __fastcall store(uint32_t id) { return of(id)->store; }
uint8_t* __fastcall wheels(uint32_t id) { return of(id) ? of(id)->wheel[0] : nullptr; }
alignas(16) uint8_t g_spare[2][0xC00], g_block[0x300];  // a wheel and a physics block the game puts in a car's place
uint8_t* g_swap[4];                                      // the first car's wheels that are others now
uint8_t* __fastcall wheelOf(uint8_t* w, uint32_t tag) {
    const uint32_t i = tag - 0x1E;
    if (i >= 4) return nullptr;
    return w == g_cars[0].wheel[0] && g_swap[i] ? g_swap[i] : w + i * 0xC00;
}
uint8_t* __fastcall render(uint32_t id) { return of(id) && of(id)->drawn ? of(id)->render : nullptr; }
SafetyHookMidFn g_setMass = nullptr;
uint64_t g_id, g_args[16], g_ret[16];
int g_n, g_siren = -1;

void make(int i) {
    Car& c = g_cars[i];
    memset(&c, 0, sizeof c);
    c.there = true;
    put(c.obj, 0x9C, uint32_t(0x40000 | i));
    put(c.comp, 0x8, c.link), put(c.link, 0x38, c.phys), put(c.comp, 0x18, c.data), put(c.comp, 0x38, c.gears), put(c.comp, 0x40, uint32_t(7));
    const float g[7] = {-3.06f, 2.36f, 1.44f, 1.1f, 0.86f, 0.69f, 0.58f};
    memcpy(c.gears, g, sizeof g);
    put(c.phys, 0x22C, 1565.f), put(c.phys, 0x23C, 1.f / 1565.f), put(c.phys, 0x244, 150.f), put(c.phys, 0x248, 6.28f);
    put(c.data, 0x9C, 60.f);
    put(c.store, 0x8, uint64_t(c.obj) | 5), put(c.store, 0x24, 2), put(c.store, 0x28, c.recs);
    c.recs[1] = uint64_t(c.chassis), c.vt[1] = uint64_t(g_image + 0x70000), put(c.chassis, 0, c.vt);
    for (auto v : {std::pair<int, float>{0xB4, .45f}, {0x100, .5f}, {0x108, .7f}, {0x8, .735f}, {0xC, 1.f / .735f}, {0xCC, .5f}, {0x188, 19.f}, {0xB8, .58f}}) put(c.chassis, size_t(v.first), v.second);
    for (auto& w : c.wheel) put(w, 0xB08, 1.f);
    put(c.render, 8, uint64_t(c.obj) | 3);
}
bool near(float a, float b) { return std::fabs(a - b) < 1e-3f * std::max(1.f, std::fabs(b)); }
}  // namespace

#ifdef KJ_ALL
#include "../../src/kerosene.h"
#include "../../src/undo.h"
#include "../../src/vhx.h"
#include <unistd.h>
extern "C" bool jaxe_mod_entry(const jaxe_host_api_t*, jaxe_mod_callbacks_t*);
#else
// What the rest of the mod gives vehicles.cpp
namespace kj {
const jaxe_host_api_t* host() { return &h; }
const std::string& modDir() { static std::string s; return s; }
void noteFault(uint32_t, uintptr_t) {}
}
SafetyHookMid safetyhook::create_mid(uintptr_t at, SafetyHookMidFn fn) { return at == uintptr_t(g_image) + 0x53808B0 ? (g_setMass = fn, SafetyHookMid(&g_setMass)) : SafetyHookMid(); }
void SafetyHookMid::reset() { if (hook_) g_setMass = nullptr, hook_ = nullptr; }
void nativeInit(uint64_t id) { g_id = id, g_n = 0; }
void nativePush64(uint64_t v) { g_args[g_n++] = v; }
uint64_t* nativeCall() {
    if (g_id == 0xD1F0E9882BD42914ull) g_ret[0] = g_args[0] - 1 < 2 && g_cars[g_args[0] - 1].there;
    if (g_id == 0x313396396BBC68B5ull) g_siren = int(g_args[2]);
    return g_ret;
}
DWORD t_ms = 1000;
ULONGLONG GetTickCount64() { return t_ms; }
#endif

int main() {
    installGuard();
    g_image = static_cast<uint8_t*>(mmap(nullptr, kImage, PROT_READ | PROT_WRITE | PROT_EXEC, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0));
    stub(0x60000, (void*)&lookup), stub(0x60100, (void*)&has), stub(0x60200, (void*)&comp), stub(0x60500, (void*)&render);
    // 1.0.2.1's own bytes for the wheels and its two copies of the wheel by tag; the made-up ones go over them once they've been read
    code(0x60300, LIT("\x89\xC8\x25\x00\x00\x3E\x00\x3D\x00\x00\x04\x00\x75\x3A"));
    const std::string head = LIT("\x41\x89\xD0\x41\x8D\x40\xE2\x83\xF8\x15\x77\x21\x89\xC0\x0F\xB6\x84\x01\xC8\x00\x00\x00\x48\x3D\xFF\x00\x00\x00");
    code(0x60400, head + LIT("\x74\x0C\x48\x8B\x89\x98\x00\x00\x00\x48\x8B\x04\xC1\xC3\x31\xC0\xC3"));
    code(0x60480, head + LIT("\x75\x03\x31\xC0\xC3\x48\x8B\x89\x98\x00\x00\x00\x48\x8B\x04\xC1\xC3"));
    const auto madeUp = [] { stub(0x1943A10, (void*)&store), stub(0x60300, (void*)&wheels), stub(0x60400, (void*)&wheelOf), stub(0x60480, (void*)&wheelOf); };
    const uint32_t b = 0x4AABD90;
    code(b + 8, LIT("\x48\x8D\x4C\x24\x20\xE8")), call(b + 14, 0x60000);
    code(b + 0x20, LIT("\x8B\xB8\x9C\x00\x00\x00"));
    code(b + 0x28, LIT("\x89\xF9\xE8")), call(b + 0x2B, 0x60100);
    code(b + 0x34, LIT("\x89\xF9\xE8")), call(b + 0x37, 0x60200);
    code(b + 0x3B, LIT("\x48\x8B\x48\x18")), code(b + 0x50, LIT("\xC5\xFA\x59\x81\x9C\x00\x00\x00"));
    // the store's typed getter: its bytes, but going to the made-up one from its first (written once it's been read)
    const uint32_t s = 0x1943A10;
    code(s, LIT("\x89\xC8\x25\x00\x00\x3E\x00\x3D\x00\x00\x04\x00\x75\x3A\x81\xE1\xFF\xFF\x01\x00\x0F\xAF\x0D")), code(s + 0x22, LIT("\x83\xC1\x17")), code(s + 0x40, LIT("\x48\x03\x81\x70\x01\x00\x00\xC3"));
    const uint32_t d = 0xFAD9BC;
    code(d, LIT("\x48\x8B\x05\x00\x00\x00\x00\x41\x89\xCF\x4C\x89\xC3\x4D\x89\xC8\x49\x89\xD6\x8B\x48\x68\xE8")), call(d + 3, 0x80000);
    put(g_image, 0x80000, uint64_t(g_descriptor)), put(g_descriptor, 0x68, 0xEDF48412u);
    code(0x70000, LIT("\x48\x8B\x05\x00\x00\x00\x00\xC3")), call(0x70003, 0x80000);  // a record's slot 1
    code(0x53808B0, LIT("\xC5\xFA\x11\x49\x4C\xE9\x06\x00\x00\x00\xCC\xCC\xCC\xCC\xCC\xCC\xC5\xFA\x10\x41\x4C"));
    const uint32_t p = 0x1293F30;
    code(p, LIT("\x41\x57\x41\x56\x41\x54\x56\x57\x55\x53\x48\x81\xEC\xA0\x00\x00\x00")), code(p + 0x3A, LIT("\x48\x83\xBE\x48\x08\x00\x00\x00")), code(p + 0x8D, LIT("\xE8")), call(p + 0x8E, 0x60500);
    for (uint32_t w : {0x90000u, 0x90400u}) code(w, LIT("\x8B\x88\x9C\x00\x00\x00\xE8")), call(w + 7, 0x60300), code(w + 0x18, LIT("\x48\x89\xC1\xE8")), call(w + 0x1C, w == 0x90000 ? 0x60400 : 0x60480);
    make(0), make(1);

    h.size = sizeof h, h.title_base = uint64_t(g_image), h.title_image_size = uint32_t(kImage);
    static std::string log;
    h.log = [](uintptr_t, jaxe_log_level_t, jaxe_utf8_t m) { log.append(reinterpret_cast<const char*>(m.data), m.len), printf("log: %.*s\n", int(m.len), m.data); };
    h.natives.on_script_thread = [] { return true; };
    h.memory.read = [](uintptr_t at, uint8_t* out, size_t n) { return memcpy(out, reinterpret_cast<void*>(at), n), true; };
    h.memory_ext.run_guarded = &runGuarded;
    h.natives_ext.find_pattern_all = [](uintptr_t, uintptr_t, size_t, jaxe_utf8_t, uintptr_t* out, size_t room) {
        // As many places as the game has and more than fit at first, the wheel lookup's two after all the others.
        constexpr size_t kAll = 70000;
        for (size_t i = 0; i < std::min(room, kAll); ++i) out[i] = uintptr_t(g_image + (i == kAll - 2 ? 0x90000 : i == kAll - 1 ? 0x90400 : 0xA0000));
        return kAll;
    };

#ifdef KJ_ALL
    char dir[] = "/tmp/kjundoXXXXXX";
    if (!mkdtemp(dir)) return 2;
    h.abi_version = JAXE_MOD_ABI_VERSION, h.title_timestamp = 1794606036u;
    h.mod_dir = h.data_dir = {reinterpret_cast<const uint8_t*>(dir), strlen(dir)}, h.mod_id = JAXE_UTF8_LIT("kerosene");
    h.natives.exists = [](uint64_t) { return true; };
    h.natives.invoke = [](uint64_t id, const uint64_t* a, size_t n, uint64_t* r, size_t) {
        if (id == 0xD1F0E9882BD42914ull) r[0] = n && a[0] - 1 < 2 && g_cars[a[0] - 1].there;
        return true;
    };
    h.memory.is_readable = [](uintptr_t, size_t) { return true; };
    h.fibers.spawn = [](uintptr_t, void (*)(uintptr_t), uintptr_t) { return uint64_t(1); };
    h.fibers.wait = [](uintptr_t, double) { return true; };
    h.keyboard.scan_code = [](uintptr_t, uint8_t) { return decltype(h.keyboard.scan_code(0, 0))(0); };
    h.code.near_alloc = [](uintptr_t, size_t, uint32_t) { return uint64_t(g_image + 0x40000); };
    h.detours.install = [](uintptr_t, const jaxe_detour_desc_t*, uint64_t* out) { return *out = 1, uint32_t(JAXE_HOOK_OK); };
    h.input_ext.set_pad_keys = [](uintptr_t, bool) {};
    static jaxe_mod_callbacks_t cb{};
    cb.size = sizeof cb;
    if (!jaxe_mod_entry(&h, &cb)) return puts("FAILED: entry"), 1;
    vhx::start();
    kj::vehicles::tick();
    for (int i = 0; i < 500 && log.find("are ready") == std::string::npos; ++i) usleep(10000);
    usleep(20000);
    madeUp();
    const Vehicle a{1, 1}, other{2, 1};
    double now = 1;
    const auto frame = [&] { undo::tick(now += .016), kj::vehicles::tick(); };
    const auto want = [&](const Vehicle& v, uint32_t field, float to) {
        undo::Value x;
        x.f[0] = to;
        return undo::set(undo::kKerosene, undo::handling(v, field), x);
    };
    const auto wheel = [](int car, int w) { return get<float>(!car && g_swap[w] ? g_swap[w] : g_cars[car].wheel[w], 0xB08); };
    for (int moved : {-1, 0, 2}) {
        make(0), make(1), memset(g_swap, 0, sizeof g_swap);
        bool ok = want(a, VH_HANDLING_GRIP, .5f) && want(a, VH_HANDLING_MASS, 3000.f) && want(a, VH_HANDLING_GEAR_RATIO(1), 3.f) && want(other, VH_HANDLING_GRIP, .7f);
        frame();
        if (moved >= 0) {
            put(g_spare[0], 0xB08, 1.25f), g_swap[moved] = g_spare[0];
            memcpy(g_block, g_cars[0].phys, sizeof g_block), put(g_block, 0x22C, 1750.f), put(g_block, 0x23C, 1.f / 1750.f), put(g_cars[0].link, 0x38, g_block);
        }
        frame(), frame();
        for (int w = 0; w < 4; ++w) ok &= near(wheel(0, w), .5f);
        uint8_t* const phys = moved >= 0 ? g_block : g_cars[0].phys;
        ok &= near(get<float>(phys, 0x22C), 3000.f);
        // The grip alone goes first: the others stay
        ok &= undo::unset(undo::kKerosene, undo::handling(a, VH_HANDLING_GRIP));
        frame(), frame();
        for (int w = 0; w < 4; ++w) ok &= near(wheel(0, w), w == moved ? 1.25f : 1.f) && near(wheel(1, w), .7f);
        ok &= near(get<float>(phys, 0x22C), 3000.f) && near(g_cars[0].gears[1], 3.f);
        ok &= undo::unsetAll(undo::kKerosene, undo::handling(a, VH_HANDLING_MASS));
        frame(), frame();
        const float own = moved >= 0 ? 1750.f : 1565.f;
        ok &= near(get<float>(phys, 0x22C), own) && near(get<float>(phys, 0x23C) * own, 1.f) && near(g_cars[0].gears[1], 2.36f);
        for (int w = 0; w < 4; ++w) ok &= near(wheel(0, w), w == moved ? 1.25f : 1.f) && near(wheel(1, w), .7f);
        undo::unsetAll(undo::kKerosene, undo::handling(other, VH_HANDLING_GRIP));
        frame();
        for (int w = 0; w < 4; ++w) ok &= near(wheel(1, w), 1.f);
        expect(ok, moved < 0 ? "through the undo list: grip, mass and gears come back" : moved ? "and with a wheel and the physics replaced" : "and with the first wheel replaced");
    }
    // Set again while a wheel and the physics block are away: back again, they still get their own
    for (int moved : {0, 2})
        for (bool again : {false, true})
            for (bool away : {false, true}) {  // away: they come back only after it's undone
                make(0), make(1), memset(g_swap, 0, sizeof g_swap);
                uint8_t* const block = g_cars[0].phys;
                bool ok = want(a, VH_HANDLING_GRIP, .5f) && want(a, VH_HANDLING_MASS, 3000.f) && want(other, VH_HANDLING_GRIP, .7f);
                frame();
                put(g_spare[0], 0xB08, 1.25f), g_swap[moved] = g_spare[0];
                memcpy(g_block, block, sizeof g_block), put(g_block, 0x22C, 1750.f), put(g_block, 0x23C, 1.f / 1750.f), put(g_cars[0].link, 0x38, g_block);
                frame();
                if (again) ok &= want(a, VH_HANDLING_GRIP, .75f) && want(a, VH_HANDLING_MASS, 2000.f);
                frame();
                const auto back = [&] { g_swap[moved] = nullptr, put(g_cars[0].link, 0x38, block), frame(), frame(); };
                if (!away) {
                    back();
                    for (int w = 0; w < 4; ++w) ok &= near(wheel(0, w), again ? .75f : .5f);
                    ok &= near(get<float>(block, 0x22C), again ? 2000.f : 3000.f);
                }
                ok &= undo::unsetAll(undo::kKerosene, undo::handling(a, VH_HANDLING_GRIP));
                if (away) {
                    ok &= near(get<float>(g_spare[0], 0xB08), 1.25f) && near(get<float>(g_block, 0x22C), 1750.f);
                    back();
                }
                for (int w = 0; w < 4; ++w) ok &= near(wheel(0, w), 1.f) && near(wheel(1, w), .7f);
                ok &= near(get<float>(block, 0x22C), 1565.f) && near(get<float>(block, 0x23C) * 1565.f, 1.f);
                undo::unsetAll(undo::kKerosene, undo::handling(other, VH_HANDLING_GRIP));
                frame();
                for (int w = 0; w < 4; ++w) ok &= near(wheel(1, w), 1.f);
                char what[120];
                snprintf(what, sizeof what, "wheel %d and the physics away, %s, back %s it's undone: their own again", moved, again ? "set again" : "not set again", away ? "after" : "before");
                expect(ok, what);
            }
    puts(g_bad ? "undo_test: FAILED" : "undo_test: ok");
    fflush(stdout);
    _exit(g_bad != 0);
#else
    const Vehicle a{1, 1}, other{2, 1}, none{5, 1}, gone{9, 1};
    float v = 0;
    expect(!vehicleHandlingGet(a, VH_HANDLING_MASS, &v), "nothing before the routines are found");
    kj::vehicles::tick();
    for (int i = 0; i < 500 && log.empty(); ++i) usleep(10000);
    usleep(20000);
    expect(log.find("are ready") != std::string::npos, "every routine is found");
    madeUp();

    Car& c = g_cars[0];
    const struct { uint32_t field; float own, to; } kSet[] = {{VH_HANDLING_MASS, 1565.f, 3000.f}, {VH_HANDLING_GRIP, 1.f, .5f}, {VH_HANDLING_BRAKE_FORCE, .45f, .9f}, {VH_HANDLING_STEERING_LOCK, .735f, 1.f},
        {VH_HANDLING_HANDBRAKE_FORCE, .5f, .25f}, {VH_HANDLING_GEAR_RATIO(1), 2.36f, 3.f}, {VH_HANDLING_TOP_SPEED, 60.f, 90.f}, {VH_HANDLING_SPEED_CAP, 150.f, 8.f}, {VH_HANDLING_TURN_CAP, 6.28f, 1.f}};
    const Car before = c;
    bool read = true, set = true, stays = true;
    for (const auto& f : kSet) read &= vehicleHandlingGet(a, f.field, &v) && near(v, f.own);
    expect(read, "each value reads as the car has it");
    expect(vehicleHandlingGet(a, VH_HANDLING_GEAR_COUNT, &v) && v == 7.f && !vehicleHandlingSet(a, VH_HANDLING_GEAR_COUNT, 5.f), "the gear count reads, and can't be set");
    for (const auto& f : kSet) set &= vehicleHandlingSet(a, f.field, f.to) && vehicleHandlingGet(a, f.field, &v) && near(v, f.to);
    expect(set, "each can be set");
    for (const auto& f : kSet) stays &= vehicleHandlingGet(other, f.field, &v) && near(v, f.own);
    expect(stays, "the other car keeps its own");
    expect(near(get<float>(c.phys, 0x23C), 1.f / 3000.f) && near(get<float>(c.chassis, 0xC), 1.f), "the inverses go along");
    expect(near(get<float>(c.data, 0x9C), 60.f), "the model's data isn't written");
    vehicleHandlingSet(a, VH_HANDLING_MASS, 2000.f);

    put(c.phys, 0x22C, 1565.f), put(c.wheel[2], 0xB08, 1.f);  // the game puts its own back
    kj::vehicles::tick();
    expect(near(get<float>(c.phys, 0x22C), 2000.f) && near(get<float>(c.wheel[2], 0xB08), .5f), "what the game puts back is written again");
    SafetyHookContext r{};
    r.rcx = uint64_t(c.phys + 0x22C - 0x4C), r.xmm1.f32[0] = 1565.f;
    if (g_setMass) g_setMass(r);
    expect(g_setMass && r.xmm1.f32[0] == 2000.f, "the game's setter gives the held mass");
    r.rcx = uint64_t(g_cars[1].phys + 0x22C - 0x4C), r.xmm1.f32[0] = 1565.f;
    if (g_setMass) g_setMass(r);
    expect(r.xmm1.f32[0] == 1565.f, "and another car its own");

    expect(!vehicleHandlingSet(a, VH_HANDLING_MASS, NAN) && !vehicleHandlingSet(a, VH_HANDLING_GRIP, 50.f) && !vehicleHandlingSet(a, 0x12345678, 1.f), "values and fields that can't be are refused");
    expect(!vehicleHandlingSet(none, VH_HANDLING_MASS, 900.f) && !vehicleHandlingSet(gone, VH_HANDLING_MASS, 900.f), "no car, and a car whose memory is gone, are refused");
    put(g_cars[1].comp, 0x38, uint64_t(0x7770000));
    expect(!vehicleHandlingGet(other, VH_HANDLING_GEAR_RATIO(1), &v), "gears that can't be read are no gears");

    vehicleHandlingReset(a);
    expect(!memcmp(before.gears, c.gears, sizeof c.gears) && !memcmp(before.phys, c.phys, sizeof c.phys) && !memcmp(before.chassis, c.chassis, sizeof c.chassis) &&
               !memcmp(before.wheel, c.wheel, sizeof c.wheel) && !memcmp(before.comp, c.comp, sizeof c.comp), "a reset gives the car back as it was");
    r.rcx = uint64_t(c.phys + 0x22C - 0x4C), r.xmm1.f32[0] = 1565.f;
    if (g_setMass) g_setMass(r);
    expect(r.xmm1.f32[0] == 1565.f, "its mass too");
    vehicleHandlingSet(a, VH_HANDLING_MASS, 3000.f), vehicleHandlingSet(a, VH_HANDLING_GRIP, .5f);
    c.there = false;
    kj::vehicles::tick();
    make(0);
    kj::vehicles::tick(), vehicleHandlingReset(Vehicle{});
    expect(near(get<float>(c.phys, 0x22C), 1565.f) && near(get<float>(c.wheel[0], 0xB08), 1.f), "a new car in a gone one's place is left alone");

    // A part the game replaces while its value is held. undo: Kerosene's undo list writes the first wheel's own grip, then resets.
    const auto grip = [&](int w) { return get<float>(g_swap[w] ? g_swap[w] : c.wheel[w], 0xB08); };
    for (int first : {2, 0})
        for (bool ticked : {true, false})
            for (bool undo : {false, true}) {
                make(0), make(1), memset(g_swap, 0, sizeof g_swap);
                put(g_spare[0], 0xB08, 1.25f);
                bool ok = vehicleHandlingSet(a, VH_HANDLING_GRIP, .5f) && vehicleHandlingSet(other, VH_HANDLING_GRIP, .7f);
                g_swap[first] = g_spare[0];
                if (ticked) kj::vehicles::tick(), ok &= near(grip(first), .5f);
                if (undo) ok &= vehicleHandlingSet(a, VH_HANDLING_GRIP, 1.f);
                vehicleHandlingReset(a);
                for (int w = 0; w < 4; ++w) ok &= near(grip(w), w == first ? 1.25f : 1.f) && near(get<float>(g_cars[1].wheel[w], 0xB08), .7f);
                vehicleHandlingReset(other);
                for (int w = 0; w < 4; ++w) ok &= near(get<float>(g_cars[1].wheel[w], 0xB08), 1.f);
                char what[120];
                snprintf(what, sizeof what, "wheel %d replaced, %s, %s: every wheel gets its own grip back", first, ticked ? "seen by a frame" : "not seen yet", undo ? "undone" : "reset");
                expect(ok, what);
            }
    make(0), memset(g_swap, 0, sizeof g_swap), put(g_spare[0], 0xB08, 1.25f), put(g_spare[1], 0xB08, .8f);
    vehicleHandlingSet(a, VH_HANDLING_GRIP, .5f);
    g_swap[1] = g_spare[0], kj::vehicles::tick(), g_swap[1] = g_spare[1], g_swap[3] = g_spare[0], kj::vehicles::tick(), g_swap[1] = nullptr, kj::vehicles::tick();
    vehicleHandlingReset(a);
    expect(near(grip(0), 1.f) && near(grip(1), 1.f) && near(grip(2), 1.f) && near(grip(3), 1.25f), "wheels that move and come back keep their own too");
    // Set again while a wheel is away. What comes back is the old wheel with the grip it last got, or a new one in its place.
    for (int first : {2, 0})
        for (bool ticked : {true, false})
            for (bool undo : {false, true})
                for (bool reused : {false, true}) {
                    make(0), make(1), memset(g_swap, 0, sizeof g_swap), put(g_spare[0], 0xB08, 1.25f);
                    bool ok = vehicleHandlingSet(a, VH_HANDLING_GRIP, .5f) && vehicleHandlingSet(other, VH_HANDLING_GRIP, .7f);
                    g_swap[first] = g_spare[0], kj::vehicles::tick();
                    ok &= vehicleHandlingSet(a, VH_HANDLING_GRIP, .75f) && near(get<float>(c.wheel[first], 0xB08), .5f);
                    if (reused) put(c.wheel[first], 0xB08, 1.1f);
                    g_swap[first] = nullptr;
                    if (ticked) kj::vehicles::tick(), ok &= near(grip(first), .75f);
                    if (undo) ok &= vehicleHandlingSet(a, VH_HANDLING_GRIP, 1.f);
                    vehicleHandlingReset(a);
                    for (int w = 0; w < 4; ++w) ok &= near(grip(w), reused && w == first ? 1.1f : 1.f) && near(get<float>(g_cars[1].wheel[w], 0xB08), .7f);
                    vehicleHandlingReset(other);
                    for (int w = 0; w < 4; ++w) ok &= near(get<float>(g_cars[1].wheel[w], 0xB08), 1.f);
                    char what[140];
                    snprintf(what, sizeof what, "grip set again while wheel %d is away, %s back, %s, %s: its own again", first, reused ? "a new one" : "the same one", ticked ? "seen by a frame" : "not seen yet", undo ? "undone" : "reset");
                    expect(ok, what);
                }
    // Reset while a wheel is away: it gets its own when it comes back, and nothing is written before or after that.
    for (int then : {0, 1, 2}) {  // 1: a new wheel comes in its place, 2: the grip is set once more first
        make(0), memset(g_swap, 0, sizeof g_swap), put(g_spare[0], 0xB08, 1.25f);
        bool ok = vehicleHandlingSet(a, VH_HANDLING_GRIP, .5f);
        g_swap[2] = g_spare[0], kj::vehicles::tick();
        vehicleHandlingReset(a), kj::vehicles::tick();
        ok &= near(grip(0), 1.f) && near(grip(2), 1.25f) && near(get<float>(c.wheel[2], 0xB08), .5f);
        put(c.wheel[0], 0xB08, .9f), kj::vehicles::tick(), ok &= near(grip(0), .9f);  // the game's own change stays
        if (then == 1) put(c.wheel[2], 0xB08, 1.1f);
        if (then == 2) ok &= vehicleHandlingSet(a, VH_HANDLING_GRIP, .6f);
        g_swap[2] = nullptr, kj::vehicles::tick();
        if (then == 2) ok &= near(grip(2), .6f), vehicleHandlingReset(a);
        ok &= near(grip(0), .9f) && near(grip(1), 1.f) && near(grip(2), then == 1 ? 1.1f : 1.f);
        put(c.wheel[2], 0xB08, .5f), kj::vehicles::tick(), ok &= near(grip(2), .5f);  // let go for good
        expect(ok, then == 1 ? "and a new wheel in its place keeps its own" : then ? "and set once more before that, it's still known" : "a wheel that is away during a reset gets its own when it comes back");
    }
    memset(g_swap, 0, sizeof g_swap);
    for (bool undo : {false, true}) {
        make(0), make(1), memcpy(g_block, c.phys, sizeof g_block);
        put(g_block, 0x22C, 1750.f), put(g_block, 0x23C, 1.f / 1750.f);
        bool ok = vehicleHandlingSet(a, VH_HANDLING_MASS, 3000.f) && vehicleHandlingSet(other, VH_HANDLING_MASS, 900.f);
        put(c.link, 0x38, g_block), kj::vehicles::tick();
        ok &= vehicleHandlingSet(a, VH_HANDLING_MASS, 2000.f);
        put(c.link, 0x38, c.phys), kj::vehicles::tick();
        ok &= near(get<float>(c.phys, 0x22C), 2000.f);
        if (undo) ok &= vehicleHandlingSet(a, VH_HANDLING_MASS, 1565.f);
        vehicleHandlingReset(a);
        ok &= near(get<float>(c.phys, 0x22C), 1565.f) && near(get<float>(c.phys, 0x23C) * 1565.f, 1.f) && near(get<float>(g_cars[1].phys, 0x22C), 900.f);
        vehicleHandlingReset(other);
        expect(ok, undo ? "and undone" : "mass set again while the physics block is away: its own mass and inverse again");
    }
    for (bool ticked : {true, false})
        for (bool undo : {false, true}) {
            make(0), make(1), memcpy(g_block, c.phys, sizeof g_block);
            put(g_block, 0x22C, 1750.f), put(g_block, 0x23C, 1.f / 1750.f);
            bool ok = vehicleHandlingSet(a, VH_HANDLING_MASS, 3000.f) && vehicleHandlingSet(other, VH_HANDLING_MASS, 900.f);
            put(c.link, 0x38, g_block);
            if (ticked) {
                kj::vehicles::tick();
                r.rcx = uint64_t(g_block + 0x22C - 0x4C), r.xmm1.f32[0] = 1750.f;
                if (g_setMass) g_setMass(r);
                ok &= near(get<float>(g_block, 0x22C), 3000.f) && near(get<float>(g_block, 0x23C), 1.f / 3000.f) && r.xmm1.f32[0] == 3000.f;
            }
            if (undo) ok &= vehicleHandlingSet(a, VH_HANDLING_MASS, 1565.f);
            vehicleHandlingReset(a);
            ok &= near(get<float>(g_block, 0x22C), 1750.f) && near(get<float>(g_block, 0x23C) * 1750.f, 1.f);
            ok &= near(get<float>(g_cars[1].phys, 0x22C), 900.f) && near(get<float>(g_cars[1].phys, 0x23C) * 900.f, 1.f);
            vehicleHandlingReset(other);
            ok &= near(get<float>(g_cars[1].phys, 0x22C), 1565.f) && near(get<float>(g_cars[1].phys, 0x23C) * 1565.f, 1.f);
            char what[120];
            snprintf(what, sizeof what, "physics replaced, %s, %s: the block gets its own mass and inverse back", ticked ? "seen by a frame" : "not seen yet", undo ? "undone" : "reset");
            expect(ok, what);
        }

    // A wheel torn off doesn't read right: the others are held, and reset, without it
    make(0), memset(g_swap, 0, sizeof g_swap);
    bool fine = vehicleHandlingSet(a, VH_HANDLING_GRIP, .5f);
    put(c.wheel[0], 0xB08, 0.f), put(c.wheel[1], 0xB08, 1.f), kj::vehicles::tick();
    fine &= grip(0) == 0.f && near(grip(1), .5f);
    vehicleHandlingReset(a);
    expect(fine && grip(0) == 0.f && near(grip(1), 1.f) && near(grip(2), 1.f) && near(grip(3), 1.f), "with a wheel torn off, the others are held and get their own back");
    make(0), put(c.wheel[1], 0xB08, 0.f);
    expect(!vehicleHandlingSet(a, VH_HANDLING_GRIP, .5f) && near(grip(0), 1.f), "wheels that don't all read right at first are left alone");

    // The component out of reach for some frames: what's held stays held, and a reset then waits for it
    const struct { uint32_t field; float own, to; } kAway[] = {{VH_HANDLING_GRIP, 1.f, .5f}, {VH_HANDLING_MASS, 1565.f, 3000.f}, {VH_HANDLING_GEAR_RATIO(1), 2.36f, 3.f}, {VH_HANDLING_BRAKE_FORCE, .45f, .9f}, {VH_HANDLING_TOP_SPEED, 60.f, 90.f}};
    for (int then : {0, 1, 2}) {  // 0: reset once it's back, 1: reset while it's away, 2: and set again after that
        make(0);
        bool ok = true;
        for (const auto& f : kAway) ok &= vehicleHandlingSet(a, f.field, f.to);
        g_noComp = true, kj::vehicles::tick();
        if (then) vehicleHandlingReset(a), kj::vehicles::tick();
        g_noComp = false, kj::vehicles::tick();
        for (const auto& f : kAway) ok &= vehicleHandlingGet(a, f.field, &v) && near(v, then ? f.own : f.to);
        if (then == 2) {
            for (const auto& f : kAway) ok &= vehicleHandlingSet(a, f.field, f.to);
            kj::vehicles::tick();
            for (const auto& f : kAway) ok &= vehicleHandlingGet(a, f.field, &v) && near(v, f.to);
        }
        vehicleHandlingReset(a);
        ok &= !memcmp(before.gears, c.gears, sizeof c.gears) && !memcmp(before.phys, c.phys, sizeof c.phys) && !memcmp(before.chassis, c.chassis, sizeof c.chassis) &&
              !memcmp(before.wheel, c.wheel, sizeof c.wheel) && !memcmp(before.comp, c.comp, sizeof c.comp);
        expect(ok, !then ? "a component out of reach for a moment: still held, then reset" : then == 1 ? "reset while it's out of reach: everything is its own when it's back" : "and it can be set and reset again");
    }
    make(0);
    bool ok = vehicleHandlingSet(a, VH_HANDLING_TOP_SPEED, 90.f) && vehicleHandlingSet(a, VH_HANDLING_GRIP, .5f);
    g_noComp = true, vehicleHandlingReset(a), g_noComp = false;
    ok &= vehicleHandlingSet(a, VH_HANDLING_GRIP, .6f) && vehicleHandlingSet(a, 0x6F4437AB, 7.f) && vehicleHandlingGet(a, VH_HANDLING_TOP_SPEED, &v) && near(v, 60.f);
    vehicleHandlingReset(a);
    expect(ok && near(grip(0), 1.f) && get<uint8_t*>(c.comp, 0x18) == c.data, "set before a frame has seen it back: from the car's own again");

    // Another component on the same car: its wheels and chassis record still have what was written, and get their own
    make(0);
    alignas(16) static uint8_t other2[0x200];
    memcpy(other2, c.comp, sizeof other2);
    ok = vehicleHandlingSet(a, VH_HANDLING_GRIP, .5f) && vehicleHandlingSet(a, VH_HANDLING_BRAKE_FORCE, .9f);
    g_otherComp = other2, kj::vehicles::tick();
    ok &= near(grip(0), 1.f) && near(grip(3), 1.f) && near(get<float>(c.chassis, 0xB4), .45f);
    expect(ok, "with another component, the wheels and brakes get their own back");
    g_otherComp = nullptr, vehicleHandlingReset(Vehicle{});
    make(0);
    ok = vehicleHandlingSet(a, VH_HANDLING_GRIP, .5f);
    g_otherComp = other2, ok &= vehicleHandlingSet(a, VH_HANDLING_GRIP, .6f), kj::vehicles::tick(), ok &= near(grip(0), .6f), vehicleHandlingReset(a), kj::vehicles::tick();
    expect(ok && near(grip(0), 1.f) && near(grip(3), 1.f), "and set again right then, their own is still known");
    g_otherComp = nullptr, vehicleHandlingReset(Vehicle{});

    // Gears replaced, and the old ones back after the reset
    make(0);
    float spare[7] = {-3.f, 2.5f, 1.5f, 1.2f, 1.f, .8f, .6f};
    ok = vehicleHandlingSet(a, VH_HANDLING_GEAR_RATIO(1), 3.f);
    put(c.comp, 0x38, spare), kj::vehicles::tick(), vehicleHandlingReset(a), kj::vehicles::tick();
    ok &= near(spare[1], 2.5f);
    put(c.comp, 0x38, c.gears), kj::vehicles::tick();
    expect(ok && near(spare[1], 2.5f) && near(c.gears[1], 2.36f), "gears that are away during a reset get their own when they come back");

    make(0);
    bool refused = true;
    for (float bad : {2.f, 0.f, -0.f, -100.f, NAN, -INFINITY}) refused &= !vehicleHandlingSet(a, VH_HANDLING_GEAR_RATIO(0), bad);
    for (int g = 1; g < 7; ++g) refused &= !vehicleHandlingSet(a, VH_HANDLING_GEAR_RATIO(g), -2.f) && !vehicleHandlingSet(a, VH_HANDLING_GEAR_RATIO(g), 0.f);
    expect(refused && !memcmp(c.gears, before.gears, sizeof c.gears) && vehicleHandlingGet(a, VH_HANDLING_GEAR_COUNT, &v) && v == 7.f, "a gear ratio of the wrong sign is refused, and the gears still read");
    expect(vehicleHandlingSet(a, VH_HANDLING_GEAR_RATIO(0), -4.f) && vehicleHandlingSet(a, VH_HANDLING_GEAR_RATIO(1), 3.f) && near(c.gears[0], -4.f) && near(c.gears[1], 3.f), "ratios of the right sign are set");
    vehicleHandlingReset(a);
    expect(!memcmp(c.gears, before.gears, sizeof c.gears), "and reset");

    char text[9];
    expect(!vehiclePlateSet(a, "TOO LONG 9") && !vehiclePlateSet(a, "A-B") && !vehiclePlateSet(a, ""), "plates that can't be are refused");
    expect(vehiclePlateSet(a, "kero 1") && !vehiclePlateGet(a, text, 9), "a plate waits for a car that isn't drawn yet");
    c.drawn = true;
    kj::vehicles::tick();
    expect(vehiclePlateGet(a, text, 9) && !strcmp(text, "KERO 1  "), "and goes on when it is");
    expect(!vehiclePlateSet(a, "LATER"), "a plate the game has made stays");
    expect(vehicleSirenTraffic(a, TRUE) && g_siren == 1 && !vehicleSirenTraffic(none, TRUE), "traffic stops for the car");
    kj::vehicles::close();
    expect(g_siren == 0 && !g_setMass, "all of it is off when the mod goes");
    puts(g_bad ? "vehicles_test: FAILED" : "vehicles_test: ok");
    return g_bad != 0;
#endif
}
