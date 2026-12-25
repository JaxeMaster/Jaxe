// vehicles.cpp against a made-up game: the routines' bytes where 1.0.2.1 has them, a car with every part it reads, a second
// car, one that isn't there and one whose memory is gone.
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
uint8_t __fastcall has(uint32_t id) { return of(id) != nullptr; }
uint8_t* __fastcall comp(uint32_t id) { return of(id)->comp; }
uint8_t* __fastcall store(uint32_t id) { return of(id)->store; }
uint8_t* __fastcall wheels(uint32_t id) { return of(id) ? of(id)->wheel[0] : nullptr; }
uint8_t* __fastcall wheelOf(uint8_t* w, uint32_t tag) { return tag < 0x22 ? w + (tag - 0x1E) * 0xC00 : nullptr; }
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

int main() {
    installGuard();
    g_image = static_cast<uint8_t*>(mmap(nullptr, kImage, PROT_READ | PROT_WRITE | PROT_EXEC, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0));
    stub(0x60000, (void*)&lookup), stub(0x60100, (void*)&has), stub(0x60200, (void*)&comp), stub(0x60300, (void*)&wheels), stub(0x60500, (void*)&render);
    // the wheel by tag: its first bytes, then on to the made-up one
    code(0x60400, LIT("\x41\x89\xD0\x41\x8D\x40\xE2")), stub(0x60407, (void*)&wheelOf);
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
    for (uint32_t w : {0x90000u, 0x90400u}) code(w, LIT("\x8B\x88\x9C\x00\x00\x00\xE8")), call(w + 7, 0x60300), code(w + 0x18, LIT("\x48\x89\xC1\xE8")), call(w + 0x1C, 0x60400);
    make(0), make(1);

    h.size = sizeof h, h.title_base = uint64_t(g_image), h.title_image_size = uint32_t(kImage);
    static std::string log;
    h.log = [](uintptr_t, jaxe_log_level_t, jaxe_utf8_t m) { log.append(reinterpret_cast<const char*>(m.data), m.len), printf("log: %.*s\n", int(m.len), m.data); };
    h.natives.on_script_thread = [] { return true; };
    h.memory.read = [](uintptr_t at, uint8_t* out, size_t n) { return memcpy(out, reinterpret_cast<void*>(at), n), true; };
    h.memory_ext.run_guarded = &runGuarded;
    h.natives_ext.find_pattern_all = [](uintptr_t, uintptr_t, size_t, jaxe_utf8_t, uintptr_t* out, size_t) { return out[0] = uintptr_t(g_image + 0x90000), out[1] = uintptr_t(g_image + 0x90400), out[2] = uintptr_t(g_image + 0xA0000), size_t(3); };

    const Vehicle a{1, 1}, other{2, 1}, none{5, 1}, gone{9, 1};
    float v = 0;
    expect(!vehicleHandlingGet(a, VH_HANDLING_MASS, &v), "nothing before the routines are found");
    kj::vehicles::tick();
    for (int i = 0; i < 500 && log.empty(); ++i) usleep(10000);
    usleep(20000);
    expect(log.find("are ready") != std::string::npos, "every routine is found");
    stub(s, (void*)&store);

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
}
