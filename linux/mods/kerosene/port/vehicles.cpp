// ViceHook's vehicle calls for the jaxe build: one car's own handling (Handling Tuner), its license plate (My License
// Plate) and traffic that stops for it (Police Siren). Ported from ViceHook 0.33.0's src/handling.cpp and src/platemod.cpp
// (MIT, Copyright (c) 2026 Ethan Aldrich), where how each was found is written down.
//
// What differs here: jaxe gives a mod no native's handler, so the routines are taken from where build 1.0.2.1 has them
// and must decode as ViceHook expects (else the feature is off, and kerosene.log says why); the mass setter is reached
// through a mid hook; and a new car's plate is put in by looking each frame instead of hooking the plate setup.
#include "host.h"

#include <windows.h>
#include "main.h"

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstring>
#include <map>
#include <mutex>
#include <safetyhook.hpp>
#include <string>
#include <thread>
#include <vector>

#include "compat/seh.h"

namespace {
void say(jaxe_log_level_t level, const std::string& s) {
    const std::string line = "vehicles: " + s;
    kj::host()->log(kj::host()->ctx, level, jaxe_utf8_t{reinterpret_cast<const uint8_t*>(line.data()), line.size()});
}
bool onScript() { return kj::host() && kj::host()->natives.on_script_thread(); }

// ---- the game's code, read through jaxe so that a page that isn't there is an answer and not a fault ----
constexpr uint32_t kSpeedBody = 0x4AABD90, kStoreFn = 0x1943A10, kChassisCode = 0xFAD9BC, kSetMass = 0x53808B0, kPlateSetup = 0x1293F30;
uintptr_t base() { return kj::host()->title_base; }
bool inImage(uintptr_t p) { return p >= base() && p < base() + kj::host()->title_image_size; }
struct Bytes {
    uint8_t b[0x140] = {};
    uintptr_t at = 0;
    bool ok = false;
    explicit Bytes(uintptr_t from) : at(from) { ok = inImage(from) && inImage(from + sizeof b) && kj::host()->memory.read(from, b, sizeof b); }
    // The offset past `lit`, searched from `from` for `n` bytes; -1 without it.
    int after(int from, int n, const char* lit, size_t len) const {
        if (!ok || from < 0) return -1;
        for (int i = from; i + int(len) <= from + n && i + len + 8 <= sizeof b; ++i)
            if (!memcmp(b + i, lit, len)) return i + int(len);
        return -1;
    }
    uint32_t u32(int i) const { uint32_t v; memcpy(&v, b + i, 4); return v; }
    uintptr_t target(int i) const { return at + i + 4 + int32_t(u32(i)); }  // of the rel32 at i
};
#define AFTER(c, from, n, lit) (c).after(from, n, lit, sizeof(lit) - 1)

using LookupFn = uint8_t*(__fastcall*)(const Entity*);
using HasFn = uint8_t(__fastcall*)(uint32_t);
using ByIdFn = uint8_t*(__fastcall*)(uint32_t);
using WheelOfFn = uint8_t*(__fastcall*)(uint8_t*, uint32_t);
struct Code {
    LookupFn lookup = nullptr;  // an entity's object
    HasFn has = nullptr;
    ByIdFn comp = nullptr;      // its handling component, by the id at kId
    ByIdFn store = nullptr;     // its own copies of its model's handling records
    uint8_t* chassisDesc = nullptr;
    ByIdFn wheels = nullptr;
    WheelOfFn wheelOf = nullptr;
    uintptr_t setMass = 0;
    ByIdFn plate = nullptr;     // its render object
} g_c;
constexpr uint32_t kId = 0x9C, kData = 0x18, kVehicleKind = 0x40000, kKindMask = 0x3E0000;
std::atomic<int> g_state{0};  // 0 not looked, 1 looking, 2 done

const char* findSpeed() {
    const Bytes c(base() + kSpeedBody);
    if (!c.ok) return "the max-speed function isn't there";
    int p = AFTER(c, 0, 0x30, "\x48\x8D\x4C\x24\x20\xE8");  // lea rcx, [rsp+0x20]; call lookup
    if (p < 0) return "the max-speed function has changed";
    const uintptr_t lookup = c.target(p);
    p = AFTER(c, 0, 0x50, "\x8B\xB8");  // mov edi, [rax + id]
    if (p < 0 || c.u32(p) != kId) return "the entity id has moved";
    p = AFTER(c, 0, 0x60, "\x89\xF9\xE8");  // mov ecx, edi; call has
    if (p < 0) return "the component check has changed";
    const uintptr_t has = c.target(p);
    p = AFTER(c, p + 4, 0x20, "\x89\xF9\xE8");  // mov ecx, edi; call component
    if (p < 0) return "the component call has changed";
    const uintptr_t comp = c.target(p);
    p = AFTER(c, p + 4, 0x10, "\x48\x8B\x48");  // mov rcx, [rax + data]
    if (p < 0 || c.b[p] != kData) return "the handling data has moved";
    if (AFTER(c, 0, 0x80, "\xC5\xFA\x59\x81\x9C\x00\x00\x00") < 0) return "the handling data's layout has changed";
    if (!inImage(lookup) || !inImage(has) || !inImage(comp)) return "a call leads out of the game";
    g_c.has = HasFn(has), g_c.comp = ByIdFn(comp), g_c.lookup = LookupFn(lookup);
    return nullptr;
}
const char* findChassis() {
    const Bytes s(base() + kStoreFn), d(base() + kChassisCode);
    if (!s.ok || memcmp(s.b, "\x89\xC8\x25\x00\x00\x3E\x00\x3D\x00\x00\x04\x00\x75\x3A\x81\xE1\xFF\xFF\x01\x00\x0F\xAF\x0D", 23) ||
        memcmp(s.b + 0x22, "\x83\xC1\x17", 3) || AFTER(s, 0x30, 0x30, "\x48\x03\x81\x70\x01\x00\x00\xC3") < 0)
        return "the record store's function has changed";
    if (!d.ok || memcmp(d.b, "\x48\x8B\x05", 3) || memcmp(d.b + 7, "\x41\x89\xCF\x4C\x89\xC3\x4D\x89\xC8\x49\x89\xD6\x8B\x48\x68\xE8", 16))
        return "the chassis record's clone has changed";
    uint64_t desc = 0;
    uint32_t kind = 0;
    const jaxe_memory_api_t& m = kj::host()->memory;
    if (!m.read(d.target(3), reinterpret_cast<uint8_t*>(&desc), 8) || !desc || !m.read(desc + 0x68, reinterpret_cast<uint8_t*>(&kind), 4) || kind != 0xEDF48412)
        return "the chassis record isn't the kind it was";
    g_c.chassisDesc = reinterpret_cast<uint8_t*>(desc), g_c.store = ByIdFn(s.at);
    return nullptr;
}
// The function under IS_VEHICLE_TYRE_BURST: mov ecx, [rax+0x9C]; call wheels; ..; mov rcx, rax; call wheel by tag. About 14,500
// places start like it, and 1.0.2.1 has wheel by tag twice: the same steps with one branch turned round. Either will do, but
// both must be known byte for byte and get what the same function gives.
bool wheelByTag(uintptr_t at) {
    static const char kHead[] = "\x41\x89\xD0\x41\x8D\x40\xE2\x83\xF8\x15\x77\x21\x89\xC0\x0F\xB6\x84\x01\xC8\x00\x00\x00\x48\x3D\xFF\x00\x00\x00";
    static const char kA[] = "\x74\x0C\x48\x8B\x89\x98\x00\x00\x00\x48\x8B\x04\xC1\xC3\x31\xC0\xC3", kB[] = "\x75\x03\x31\xC0\xC3\x48\x8B\x89\x98\x00\x00\x00\x48\x8B\x04\xC1\xC3";
    constexpr size_t kN = sizeof kHead - 1, kM = sizeof kA - 1;
    static_assert(sizeof kA == sizeof kB, "the same steps");
    uint8_t is[kN + kM] = {};
    return kj::host()->memory.read(at, is, sizeof is) && !memcmp(is, kHead, kN) && (!memcmp(is + kN, kA, kM) || !memcmp(is + kN, kB, kM));
}
const char* findWheels() {
    std::vector<uintptr_t> at(1u << 15);
    const jaxe_host_api_t* h = kj::host();
    if (!h->natives_ext.find_pattern_all) return "jaxe can't search the game";
    const auto search = [&] { return h->natives_ext.find_pattern_all(h->natives_ext.ctx, base(), h->title_image_size, JAXE_UTF8_LIT("8B 88 9C 00 00 00 E8 ? ? ? ?"), at.data(), at.size()); };
    size_t n = search();  // of all there are, also of those that didn't fit
    if (n > at.size()) at.resize(n), n = std::min(search(), at.size());
    uintptr_t wheels = 0, wheelOf = 0;
    for (size_t i = 0; i < n; ++i) {
        const Bytes c(at[i]);
        const int p = AFTER(c, 11, 0x30, "\x48\x89\xC1\xE8");
        if (p < 0) continue;
        const uintptr_t w = c.target(7), o = c.target(p);
        if (!inImage(w) || !inImage(o) || !wheelByTag(o)) continue;
        if (wheels && wheels != w) return "more than one function looks like the wheel lookup";
        if (!wheels) wheels = w, wheelOf = o;
    }
    if (!wheels) return "the wheel lookup isn't there";
    uint8_t is[12] = {};  // the typed getter of a vehicle's component, as the record store's
    if (!h->memory.read(wheels, is, sizeof is) || memcmp(is, "\x89\xC8\x25\x00\x00\x3E\x00\x3D\x00\x00\x04\x00", sizeof is)) return "the wheels' function has changed";
    g_c.wheels = ByIdFn(wheels), g_c.wheelOf = WheelOfFn(wheelOf);
    return nullptr;
}
const char* findMass() {
    const Bytes c(base() + kSetMass);
    if (!c.ok || memcmp(c.b, "\xC5\xFA\x11\x49\x4C\xE9\x06\x00\x00\x00\xCC\xCC\xCC\xCC\xCC\xCC\xC5\xFA\x10\x41\x4C", 21)) return "the mass setter has changed";
    g_c.setMass = c.at;
    return nullptr;
}
const char* findPlate() {
    const Bytes c(base() + kPlateSetup);
    if (!c.ok || memcmp(c.b, "\x41\x57\x41\x56\x41\x54\x56\x57\x55\x53\x48\x81\xEC\xA0\x00\x00\x00", 17) || c.b[0x8D] != 0xE8 ||
        AFTER(c, 0, 0x60, "\x48\x83\xBE\x48\x08\x00\x00\x00") < 0 || !inImage(c.target(0x8E)))
        return "the plate setup has changed";
    g_c.plate = ByIdFn(c.target(0x8E));
    return nullptr;
}
// The wheels are searched for in the whole game, so this runs on a thread of its own.
void look() {
    const struct { const char* what; const char* (*find)(); } kParts[] = {
        {"handling and plates", findSpeed}, {"brakes and steering", findChassis}, {"weight in motion", findMass}, {"license plates", findPlate}, {"grip", findWheels}};
    std::string off;
    for (const auto& p : kParts)
        if (const char* why = p.find()) off += (off.empty() ? "" : "; ") + std::string(p.what) + ": " + why;
    say(off.empty() ? JAXE_LOG_INFO : JAXE_LOG_WARN, off.empty() ? "handling, grip and plates are ready" : "not available: " + off);
    g_state.store(2, std::memory_order_release);
}
bool found() { return g_state.load(std::memory_order_acquire) == 2; }

// ---- a vehicle's parts ----
bool pointer(const void* p) { const uintptr_t v = uintptr_t(p); return v >= 0x10000 && v < 0x800000000000ull && !(v & 3); }
uint8_t* objectOf(const Vehicle& v) {  // null for what isn't a vehicle, or is gone
    if (!found() || !g_c.lookup || !v.valid() || !onScript()) return nullptr;
    __try {
        uint8_t* o = g_c.lookup(&v);
        return pointer(o) && (*reinterpret_cast<uint32_t*>(o + kId) & kKindMask) == kVehicleKind ? o : nullptr;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
    }
    return nullptr;
}
uint8_t* componentOf(const Vehicle& v) {
    uint8_t* o = objectOf(v);
    if (!o) return nullptr;
    __try {
        const uint32_t id = *reinterpret_cast<uint32_t*>(o + kId);
        uint8_t* c = g_c.has(id) ? g_c.comp(id) : nullptr;
        return pointer(c) ? c : nullptr;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
    }
    return nullptr;
}

// Every field here is a float in memory: where it is, for each kind. All of these run guarded (guarded(), below).
struct ChassisField { uint32_t field, at; };
constexpr ChassisField kChassis[] = {{VH_HANDLING_BRAKE_FORCE, 0xB4}, {VH_HANDLING_TRACTION_BIAS, 0x100}, {VH_HANDLING_LOW_SPEED_TRACTION_LOSS, 0x108},
                                     {VH_HANDLING_STEERING_LOCK, 0x8}, {VH_HANDLING_HANDBRAKE_FORCE, 0xCC}, {VH_HANDLING_WHEEL_MASS, 0x188},
                                     {VH_HANDLING_BRAKE_BIAS, 0xB8}};
constexpr int kChassisN = int(sizeof kChassis / sizeof kChassis[0]), kLock = 3, kMaxWheels = 8;
constexpr uint32_t kLockInverse = 0xC, kGripAt = 0xB08, kMaxGears = 16;
// The fields of the model's shared data, 4 bytes each from +0x14 on, by the hashes vehiclehandling.zmt names them with.
constexpr uint32_t kDataFields[] = {
    0x6F4437AB, 0x50FEE6C4, 0x91EB9D8B, 0x837AB9C8, 0xCDB4D0B9, 0x0D90486E, 0x90B105F5, 0xDA10417C, 0x3E403B3C, 0x33C2204F, 0x116E4545, 0x94F73490, 0xA09AA589,
    0xF4825837, 0xE3474432, 0x630D3AB6, 0xCD3A36A5, 0x45B3E19E, 0x138D6563, 0x50A21068, 0xF3882348, 0xE04CCCD3, 0x8714A694, 0x81F82D80, 0x97489747, 0x7DA8B4B1,
    0x5C8717D7, 0xDFFF1519, 0x70AC2122, 0x2247B8D5, 0x9562EE7A, 0xEFAB750C, 0x6641AB8B, 0x3AEF1384, 0xB52D7A76, 0x5C9AB192, 0x156E7A10, 0x589D4EDB};
constexpr size_t kDataSize = 0xF8;
enum class Kind { None, Data, Chassis, Grip, Gear, Physics };
Kind kindOf(uint32_t f, int* i) {
    *i = 0;
    for (int k = 0; k < kChassisN; ++k)
        if (kChassis[k].field == f) return *i = k, Kind::Chassis;
    if (f == VH_HANDLING_GRIP) return Kind::Grip;
    if (f - VH_HANDLING_GEAR_RATIO(0) < kMaxGears) return *i = int(f - VH_HANDLING_GEAR_RATIO(0)), Kind::Gear;
    if (f == VH_HANDLING_MASS || f == VH_HANDLING_SPEED_CAP || f == VH_HANDLING_TURN_CAP) return Kind::Physics;
    for (size_t k = 0; k < sizeof kDataFields / 4; ++k)
        if (kDataFields[k] == f) return *i = int(0x14 + 4 * k), Kind::Data;
    return Kind::None;
}
bool chassisOk(int i, float v) {
    if (!std::isfinite(v)) return false;
    if (i == 1 || i == 6) return v >= 0.f && v <= 1.f;
    return v > 0.f && v < (i == kLock ? 1.571f : i == 5 ? 1000.f : 10.f);
}
// Only what the readers below take back: a value they refuse could never be reset.
bool valueOk(Kind k, int i, uint32_t field, float v) {
    if (!std::isfinite(v)) return false;
    switch (k) {
        case Kind::Chassis: return chassisOk(i, v);
        case Kind::Grip: return v > 0.f && v < 10.f;
        case Kind::Gear: return i == 0 ? v < 0.f && v > -100.f : v > 0.f && v < 100.f;  // 0 is reverse
        case Kind::Physics: return field == VH_HANDLING_MASS ? v > 1.f && v < 1e6f : v > 0.f && v < 1e4f;
        default: return k == Kind::Data;
    }
}
uint8_t* chassisIn(uint8_t* obj) {
    uint8_t* s = g_c.store(*reinterpret_cast<uint32_t*>(obj + kId));
    if (!pointer(s)) return nullptr;
    if ((*reinterpret_cast<uint64_t*>(s + 8) & ~0xFull) != (uint64_t(obj) & ~0xFull)) return nullptr;
    const int32_t n = *reinterpret_cast<int32_t*>(s + 0x24);
    uint8_t** recs = *reinterpret_cast<uint8_t***>(s + 0x28);
    if (n <= 0 || n > 64 || !pointer(recs)) return nullptr;
    for (int32_t i = 0; i < n; ++i) {
        uint8_t* r = recs[i];
        if (!pointer(r)) continue;
        const uint8_t* f = (*reinterpret_cast<uint8_t***>(r))[1];
        if (f[0] != 0x48 || f[1] != 0x8B || f[2] != 0x05 || f[7] != 0xC3) continue;  // mov rax, [rip+..]; ret
        if (*reinterpret_cast<uint8_t* const*>(f + 7 + *reinterpret_cast<const int32_t*>(f + 3)) != g_c.chassisDesc) continue;
        for (int k = 0; k < kChassisN; ++k)
            if (!chassisOk(k, *reinterpret_cast<float*>(r + kChassis[k].at))) return nullptr;
        const float lock = *reinterpret_cast<float*>(r + kChassis[kLock].at);
        return std::fabs(lock * *reinterpret_cast<float*>(r + kLockInverse) - 1.f) < 0.01f ? r : nullptr;
    }
    return nullptr;
}
// all: every wheel must read right, as before the first write. Later one that doesn't (torn off, say) is left out, not the others.
int wheelsIn(uint8_t* obj, bool all, float* out[kMaxWheels]) {
    uint8_t* w = g_c.wheels(*reinterpret_cast<uint32_t*>(obj + kId));
    if (!pointer(w)) return 0;
    int n = 0;
    for (uint32_t tag = 0x1E; tag < 0x1E + uint32_t(kMaxWheels); ++tag) {
        uint8_t* wheel = g_c.wheelOf(w, tag);
        if (!pointer(wheel)) continue;
        float* g = reinterpret_cast<float*>(wheel + kGripAt);
        if (std::find(out, out + n, g) != out + n) continue;
        if (!(*g > 0.f && *g < 10.f)) {
            if (all) return 0;
            continue;
        }
        out[n++] = g;
    }
    return n;
}
float* gearsIn(uint8_t* comp, uint32_t* n) {
    float* g = *reinterpret_cast<float**>(comp + 0x38);
    *n = *reinterpret_cast<uint32_t*>(comp + 0x40);
    return pointer(g) && *n >= 2 && *n <= kMaxGears && g[0] < 0.f && g[0] > -100.f && g[1] > 0.f && g[1] < 100.f ? g : nullptr;
}
// pair: the mass and its inverse must match. A held value is written again without it, as the game puts its mass back first.
float* physicsIn(uint8_t* comp, uint32_t field, bool pair) {
    uint8_t* a = *reinterpret_cast<uint8_t**>(comp + 0x8);
    uint8_t* b = pointer(a) ? *reinterpret_cast<uint8_t**>(a + 0x38) : nullptr;
    if (!pointer(b)) return nullptr;
    float* m = reinterpret_cast<float*>(b + 0x22C);
    if (!(m[0] > 1.f && m[0] < 1e6f) || !(m[4] > 0.f && m[4] < 1.f) || (pair && std::fabs(m[0] * m[4] - 1.f) >= 0.01f)) return nullptr;
    if (field == VH_HANDLING_MASS) return m;
    float* cap = reinterpret_cast<float*>(b + (field == VH_HANDLING_TURN_CAP ? 0x248 : 0x244));
    return *cap > 0.f && *cap < 1e4f ? cap : nullptr;
}

// ---- what was changed, and the car's own to put back ----
struct Spot {
    float* at = nullptr;
    float own = 0.f, wrote = 0.f;  // the car's own, and what was last written here: a place it left isn't written again
};
struct Held {  // one field of one car
    Vehicle car;
    uint8_t* comp = nullptr;  // its handling component then: another one now means another car
    Kind kind = Kind::None;
    float value = 0.f;
    bool held = true;        // false after a reset, while a place that was away then may still come back with the value set here
    int now = 0, count = 0;  // the places it is at now come first, then ones it was at before
    Spot spots[2 * kMaxWheels];
};
struct Copy {
    Vehicle car;
    uint8_t *model, *mine;
    bool reset = false;  // to go once the car's component can be read again
};
std::map<std::pair<uint8_t*, uint32_t>, Held> g_held;  // by component and field. Script thread only, all of these
std::map<uint8_t*, Copy> g_copies;
std::vector<Vehicle> g_sirens;

// The places of a field on the car now: up to a wheel each. 0: it can't be read there. first: nothing is held there yet.
int spotsOf(const Vehicle& v, uint8_t* comp, Kind kind, int i, uint32_t field, bool first, float* out[kMaxWheels]) {
    uint8_t* obj = objectOf(v);
    if (!obj || !comp) return 0;
    volatile int n = 0;
    __try {
        if (kind == Kind::Chassis && g_c.store) {
            if (uint8_t* r = chassisIn(obj)) out[0] = reinterpret_cast<float*>(r + kChassis[i].at), n = 1;
        } else if (kind == Kind::Grip && g_c.wheels) {
            n = wheelsIn(obj, first, out);
        } else if (kind == Kind::Gear) {
            uint32_t gears = 0;
            float* g = gearsIn(comp, &gears);
            if (g && uint32_t(i) < gears) out[0] = g + i, n = 1;
        } else if (kind == Kind::Physics) {
            if (float* p = physicsIn(comp, field, first)) out[0] = p, n = 1;
        } else if (kind == Kind::Data) {
            uint8_t* d = *reinterpret_cast<uint8_t**>(comp + kData);
            if (pointer(d)) out[0] = reinterpret_cast<float*>(d + i), n = 1;
        }
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        n = 0;
    }
    return n;
}
// The places as they are now, before anything is written to them: one it had keeps the car's own value from before, one that
// is new (a wheel or a physics block the game replaced) gives its own. One that went and comes back is the old one only while
// it still has what was last written there. After a reset that goes for every place, as the game may write them then.
// False when nothing moved, or a place can't be read (h stays as it was then).
bool follow(Held& h, float* const at[], int n) {
    bool same = h.held && n == h.now;
    for (int k = 0; same && k < n; ++k) same = h.spots[k].at == at[k];
    if (same) return false;
    float is[kMaxWheels] = {};
    volatile bool ok = true;
    __try {
        for (int k = 0; k < n; ++k) is[k] = *at[k];
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        ok = false;
    }
    if (!ok) return false;
    const Held was = h;
    for (int k = 0; k < n; ++k) {
        h.spots[k] = {at[k], is[k], is[k]};
        for (int w = 0; w < was.count; ++w)
            if (was.spots[w].at == at[k] && ((h.held && w < was.now) || is[k] == was.spots[w].wrote)) h.spots[k].own = was.spots[w].own;
    }
    h.count = h.now = n;
    for (int w = 0; w < was.count && h.count < 2 * kMaxWheels; ++w)
        if (std::find(at, at + n, was.spots[w].at) == at + n) h.spots[h.count++] = was.spots[w];
    return true;
}
void put(float* p, uint32_t field, float v) {
    __try {
        *p = v;
        if (field == VH_HANDLING_MASS) p[4] = 1.f / v;
        if (field == VH_HANDLING_STEERING_LOCK) p[1] = 1.f / v;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
    }
}
// To the places it is at now, once follow has their own: the held value, or each its own back.
void write(Held& h, float* const at[], int n, uint32_t field, bool own) {
    for (int k = 0; k < n; ++k)
        for (int w = 0; w < h.now; ++w)
            if (h.spots[w].at == at[k]) put(at[k], field, h.spots[w].wrote = own ? h.spots[w].own : h.value);
}
uint8_t* dataOf(uint8_t* comp) {
    __try {
        return *reinterpret_cast<uint8_t**>(comp + kData);
    } __except (EXCEPTION_EXECUTE_HANDLER) {
    }
    return nullptr;
}
bool point(uint8_t* comp, uint8_t* data) {
    __try {
        *reinterpret_cast<uint8_t**>(comp + kData) = data;
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
    }
    return false;
}
bool copyOut(uint8_t* to, const uint8_t* from) {
    __try {
        memcpy(to, from, kDataSize);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
    }
    return false;
}

// The game sets a driven car's mass every frame after the scripts, through one small function: for a held car the held
// mass goes in instead. Its archetype is the mass's place less 0x4C. Read on the game's threads: atomics only.
constexpr int kArchMax = 32;
std::atomic<uint64_t> g_arch[kArchMax];
std::atomic<float> g_archMass[kArchMax];
int g_archUsed = 0;
SafetyHookMid g_massHook;
bool g_massTried = false;
void onSetMass(SafetyHookContext& c) {
    for (int i = 0; i < kArchMax; ++i) {
        const uint64_t a = g_arch[i].load(std::memory_order_acquire);
        if (!a) return;  // the list has no gaps
        if (a == c.rcx) return void(c.xmm1.f32[0] = g_archMass[i].load(std::memory_order_relaxed));
    }
}
// A car's component can be out of reach for a moment: null then, and nothing is known. Another one isn't the car's from
// before, but the wheels and the chassis record aren't in it, and may still have what was written.
bool letGo(const Held& h, const uint8_t* comp) { return comp && comp != h.comp && h.kind != Kind::Grip && h.kind != Kind::Chassis; }
void publishMasses() {
    int n = 0;
    for (const auto& h : g_held) {
        if (h.first.second != VH_HANDLING_MASS || !h.second.held || n == kArchMax) continue;
        const uint64_t a = uint64_t(h.second.spots[0].at) - 0x4C;
        if (g_arch[n].load(std::memory_order_relaxed) != a) g_arch[n].store(~0ull, std::memory_order_release);
        g_archMass[n].store(h.second.value, std::memory_order_relaxed);
        g_arch[n++].store(a, std::memory_order_release);
    }
    for (int i = n; i < g_archUsed; ++i) g_arch[i].store(0, std::memory_order_release);
    g_archUsed = n;
}
void hookMass() {
    if (g_massTried || !g_c.setMass) return;
    g_massTried = true;
    g_massHook = safetyhook::create_mid(g_c.setMass, &onSetMass);
    say(g_massHook ? JAXE_LOG_INFO : JAXE_LOG_WARN, g_massHook ? "the game's mass setter is held" : "the game's mass setter can't be held: a set weight may not last while you drive");
}

bool exists(const Vehicle& v) {
    nativeInit(0xD1F0E9882BD42914ull);  // DOES_ENTITY_EXIST
    nativePush64(v.a), nativePush64(v.b);
    const uint64_t* r = nativeCall();
    return r && (r[0] & 0xFF);
}
void actAsSiren(const Vehicle& v, bool on) {  // SET_VEHICLE_ACT_AS_IF_HAS_SIREN_ON
    nativeInit(0x313396396BBC68B5ull);
    nativePush64(v.a), nativePush64(v.b), nativePush64(on ? 1 : 0);
    nativeCall();
}

// ---- plates ----
// The text is 8 bytes of the car's render object, zero until the game makes the plate about a second after the car: what
// is there by then is what it draws.
constexpr size_t kPlateLen = 8, kPlateText = 0x508, kPlateOwner = 8;
struct Want {
    Vehicle car;
    char text[kPlateLen];
    ULONGLONG until;
};
std::vector<Want> g_wants;
uint8_t* plateOf(const Vehicle& v) {
    uint8_t* o = g_c.plate ? objectOf(v) : nullptr;
    if (!o) return nullptr;
    __try {
        uint8_t* r = g_c.plate(*reinterpret_cast<uint32_t*>(o + kId));
        return pointer(r) && (*reinterpret_cast<uint64_t*>(r + kPlateOwner) & ~0xFull) == (uint64_t(o) & ~0xFull) ? r + kPlateText : nullptr;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
    }
    return nullptr;
}
bool putPlate(uint8_t* at, const char* text) {
    __try {
        uint64_t now;
        memcpy(&now, at, 8);
        if (now) return false;
        memcpy(at, text, kPlateLen);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
    }
    return false;
}
bool plateText(const char* in, char* out) {
    const size_t n = in ? strlen(in) : 0;
    if (!n || n > kPlateLen) return false;
    memset(out, ' ', kPlateLen);
    for (size_t i = 0; i < n; ++i) {
        const char c = in[i] >= 'a' && in[i] <= 'z' ? char(in[i] - 32) : in[i];
        if (!((c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == ' ')) return false;
        out[i] = c;
    }
    return true;
}
// The model's own data again. False while the car is there and its component can't be read.
bool putBack(uint8_t* comp, const Copy& c) {
    uint8_t* const now = componentOf(c.car);
    if (!now && exists(c.car)) return false;
    if (now == comp && dataOf(comp) == c.mine) point(comp, c.model);
    return true;
}
}  // namespace

BOOL vehicleHandlingGet(Vehicle v, uint32_t field, float* out) {
    if (!out) return FALSE;
    uint8_t* comp = componentOf(v);
    if (!comp) return FALSE;
    if (field == VH_HANDLING_GEAR_COUNT) {
        volatile uint32_t gears = 0;
        __try {
            uint32_t n = 0;
            if (gearsIn(comp, &n)) gears = n;
        } __except (EXCEPTION_EXECUTE_HANDLER) {
            gears = 0;
        }
        return gears ? (*out = float(gears), TRUE) : FALSE;
    }
    int i;
    const Kind kind = kindOf(field, &i);
    float* at[kMaxWheels] = {};
    if (kind == Kind::None || !spotsOf(v, comp, kind, i, field, false, at)) return FALSE;
    __try {
        *out = *at[0];
        return TRUE;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
    }
    return FALSE;
}

BOOL vehicleHandlingSet(Vehicle v, uint32_t field, float value) {
    int i;
    const Kind kind = kindOf(field, &i);
    if (kind == Kind::None || !valueOk(kind, i, field, value)) return FALSE;
    uint8_t* comp = componentOf(v);
    if (!comp) return FALSE;
    if (kind == Kind::Data) {  // a copy of the model's data for this car alone
        uint8_t* data = dataOf(comp);
        if (!pointer(data)) return FALSE;
        auto it = g_copies.find(comp);
        if (it == g_copies.end() || it->second.mine != data) {
            auto* mine = static_cast<uint8_t*>(aligned_alloc(16, 0x100));  // never freed: the game may still read it
            if (!mine || !copyOut(mine, data) || !point(comp, mine)) return FALSE;
            g_copies[comp] = {v, data, mine};
            data = mine;
        } else if (it->second.reset) {
            if (!copyOut(data, it->second.model)) return FALSE;
            it->second.reset = false;
        }
        memcpy(data + i, &value, 4);
        return TRUE;
    }
    float* at[kMaxWheels] = {};
    const std::pair<uint8_t*, uint32_t> key{comp, field};
    for (auto was = g_held.begin(); was != g_held.end(); ++was) {  // the car had another component a frame ago
        if (!(was->second.car == v) || was->first.second != field || was->first.first == comp || letGo(was->second, comp)) continue;
        Held h = was->second;
        h.held = false, h.now = 0;
        g_held.erase(was), g_held[key] = h;
        break;
    }
    auto it = g_held.find(key);
    const bool again = it != g_held.end() && it->second.car == v;
    const int n = spotsOf(v, comp, kind, i, field, !again || !it->second.held, at);
    if (!n) return FALSE;
    Held h;
    if (again) h = it->second;
    if (!follow(h, at, n) && (!again || !h.held)) return FALSE;
    h.car = v, h.comp = comp, h.kind = kind, h.value = value, h.held = true;
    write(h, at, n, field, false);
    g_held[key] = h;
    if (field == VH_HANDLING_MASS) publishMasses(), hookMass();
    return TRUE;
}

void vehicleHandlingReset(Vehicle v) {
    if (!onScript()) return;
    for (auto it = g_held.begin(); it != g_held.end();) {
        Held& h = it->second;
        if (v.valid() && !(h.car == v)) { ++it; continue; }
        const uint32_t field = it->first.second;
        int i;
        const Kind kind = kindOf(field, &i);
        float* at[kMaxWheels] = {};
        // Only on the car it was: a car that's gone, or came back as another object, is left alone.
        uint8_t* const comp = componentOf(h.car);
        const int n = comp == h.comp ? spotsOf(h.car, h.comp, kind, i, field, false, at) : 0;
        if (n) follow(h, at, n);  // a part replaced since the last frame keeps what it has
        else h.now = 0;
        write(h, at, n, field, true);
        h.held = false;
        // A part that is away now is given its own when it comes back
        it = h.count > h.now && !letGo(h, comp) && exists(h.car) ? std::next(it) : g_held.erase(it);
    }
    publishMasses();
    for (auto it = g_copies.begin(); it != g_copies.end();) {
        if (v.valid() && !(it->second.car == v)) { ++it; continue; }
        it->second.reset = true;
        it = putBack(it->first, it->second) ? g_copies.erase(it) : std::next(it);
    }
}

BOOL vehicleSirenTraffic(Vehicle v, BOOL on) {
    if (!onScript() || !v.valid() || !exists(v)) return FALSE;
    actAsSiren(v, on != FALSE);
    const auto it = std::find(g_sirens.begin(), g_sirens.end(), v);
    if (on && it == g_sirens.end()) g_sirens.push_back(v);
    if (!on && it != g_sirens.end()) g_sirens.erase(it);
    return TRUE;
}

BOOL vehiclePlateGet(Vehicle v, char* out, int cap) {
    if (!out || cap < int(kPlateLen) + 1) return FALSE;
    out[0] = 0;
    const uint8_t* at = plateOf(v);
    if (!at) return FALSE;
    __try {
        for (size_t i = 0; i < kPlateLen; ++i) out[i] = at[i] ? char(at[i]) : ' ';
        out[kPlateLen] = 0;
        return TRUE;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        out[0] = 0;
    }
    return FALSE;
}

BOOL vehiclePlateSet(Vehicle v, const char* text) {
    Want w{v, {}, GetTickCount64() + 5000};
    if (!plateText(text, w.text) || !g_c.plate || !objectOf(v)) return FALSE;
    if (uint8_t* at = plateOf(v)) return putPlate(at, w.text) ? TRUE : FALSE;
    if (g_wants.size() >= 16) g_wants.erase(g_wants.begin());
    g_wants.push_back(w);  // its object isn't made yet: looked for each frame
    return TRUE;
}

namespace kj::vehicles {
// Script thread, every frame: set values the game puts back are written again, and plates go on cars just made.
void tick() {
    int none = 0;
    if (g_state.load() == 0 && g_state.compare_exchange_strong(none, 1)) std::thread(look).detach();
    if (!found()) return;
    const ULONGLONG now = g_wants.empty() ? 0 : GetTickCount64();
    for (size_t i = 0; i < g_wants.size();) {
        uint8_t* at = plateOf(g_wants[i].car);
        if (at) putPlate(at, g_wants[i].text);
        if (at || now > g_wants[i].until) g_wants.erase(g_wants.begin() + long(i));
        else ++i;
    }
    bool masses = false;
    for (auto it = g_held.begin(); it != g_held.end();) {
        Held& h = it->second;
        const uint32_t field = it->first.second;
        uint8_t* const comp = componentOf(h.car);
        if (!exists(h.car) || letGo(h, comp)) {  // gone: its values are let go, never written again
            masses |= field == VH_HANDLING_MASS;
            it = g_held.erase(it);
            continue;
        }
        if (comp && comp != h.comp && h.held) h.held = false, h.now = 0;
        if (comp && (!h.held || h.kind == Kind::Grip || h.kind == Kind::Physics)) {
            int i;
            kindOf(field, &i);
            float* at[kMaxWheels] = {};
            const int n = spotsOf(h.car, h.comp, h.kind, i, field, false, at);
            if (n && follow(h, at, n)) masses |= h.held && field == VH_HANDLING_MASS;
            write(h, at, n, field, !h.held);
            if (!h.held && h.count == h.now) {  // all are back
                it = g_held.erase(it);
                continue;
            }
        }
        ++it;
    }
    if (masses) publishMasses();
    for (auto it = g_copies.begin(); it != g_copies.end();)
        it = !exists(it->second.car) || (it->second.reset && putBack(it->first, it->second)) ? g_copies.erase(it) : std::next(it);
}
// The mod goes: every car back on its own values. From any thread; without the game's script thread only the hook goes.
void close() {
    if (onScript()) {
        vehicleHandlingReset(Vehicle{});
        g_held.clear(), g_copies.clear();
        for (const Vehicle& v : g_sirens)
            if (exists(v)) actAsSiren(v, false);
        g_sirens.clear();
    }
    g_massHook.reset();
}
}  // namespace kj::vehicles
